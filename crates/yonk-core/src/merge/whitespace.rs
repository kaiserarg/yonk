//! Whitespace-insensitive merge of one unit both sides changed (bead
//! yonk-4h9e, class `formatting_whitespace` of docs/bench/SAME_ENTITY.md).
//!
//! When one side only re-spaced a line (`join( '-' )`, `1024 *  2`, trailing
//! blanks, re-indentation) and the other side edited that line or one next
//! to it, the line merge conflicts although the first change means nothing.
//! Here every line gets a *key*: its tokens with layout whitespace dropped
//! (see [`Line::key`]). A hunk of one side whose lines have the same keys as
//! the base lines it replaces is whitespace-only; when it touches a change
//! of the other side it is undone (the other side's lines win), and when
//! both sides replaced the same base lines with lines of equal keys, theirs
//! takes ours' lines. The line merge then runs again on the two adjusted
//! sides, and only a clean result is returned.
//!
//! Each adjusted side is token for token the side it came from, so a clean
//! merge of the adjusted sides is a merge of what the sides meant. That
//! holds only where whitespace is layout, so this runs for JS, TS and Go.
//! Python, where indentation is syntax, only gets the last step below, for
//! blank lines alone. A line is only given a key when its whitespace is
//! certain to be layout:
//!
//! - whitespace inside string literals and comments is kept verbatim (a Go
//!   `//go:build` directive is not `// go:build`);
//! - a line that starts or ends inside a block comment, a template literal
//!   or a Go raw string, or holds a backtick at all, has no key;
//! - in JS/TS, a line with a `/` that may start a regex has no key, and when
//!   the rest of that line could open a string or comment (so the lexer can
//!   no longer be sure where it is) no later line has one either;
//! - JS/TS units that may hold JSX, where text whitespace is content, are
//!   left alone entirely: in JS and TSX any `<a`, `</`, `<>` or `/>` counts,
//!   in TS only a closer (`</`, `/>`), so generics are fine there (bead
//!   yonk-todgi, see [`may_hold_jsx`]). A `.ts` file whose three versions
//!   all parsed with the TypeScript grammar has no JSX, so nothing is
//!   looked for there (bead yonk-cw5k9.60);
//! - a run of spaces between two word characters, or two operator
//!   characters (`+ +` is not `++`), stays one space, and so does one next
//!   to a `.` where a number is involved (`1 .x` is not `1.x`); elsewhere a
//!   space next to a `.` is layout (`q\n.then(f)` keys as `q.then(f)`).
//!
//! A line without a key only matches itself, byte for byte.
//!
//! A hunk may also join or split lines (bead yonk-bm7z: theirs puts an
//! `if` and its one-statement body on one line). It is whitespace-only when
//! its lines and the base lines, keyed and joined (see [`relaid`]), give
//! the same key and every line break that differs is provably layout for
//! JS's and Go's semicolon insertion (see [`break_is_layout`]). Undoing such
//! a hunk puts base's line breaks back, which means the same code. When the
//! hunk joins base lines onto one line and the other side only edited
//! inside them, the join is kept instead (bead yonk-nvpg, see [`rejoin`]):
//! the other side's lines are joined the same way, when that is layout too.
//!
//! Last, a side's pure deletion that the diff placed next to the other
//! side's change may slide over base lines with the same keys (bead
//! yonk-o9vv, see [`slide_deletions`]): deleting the empty line of
//! `\t\t\n\n` is deleting its tab line, give or take whitespace. A pure
//! insertion slides the same way (bead yonk-d0ai, see
//! [`slide_insertions`]), more strictly: only over keyed lines. Neither
//! slide passes a line the other side changed.
//!
//! When all of that finds no clean merge, a side that only added or removed
//! blank lines, or re-indented lines too, inside a region the other side
//! deleted or replaced gives way to it (bead yonk-ccmsd.10, see
//! [`yield_layout`]). A blank line merely next to the other side's edit
//! stays a conflict, and so does a region where the layout side also
//! changed a token.
//!
//! That last step is the only one Python takes (bead yonk-8v4xz). Its own
//! lexer ([`python`]) keys a line by its exact text, so only blank lines
//! outside strings can give way, never indentation or spacing, and it gives
//! up on the whole unit where it can't be sure what is a string.
//!
//! None of this runs when one side moved the unit into or out of a block
//! ([`same_block`], bead yonk-a9k0j). Its re-indentation is then not mere
//! layout: undoing it next to a statement the other side added would merge
//! clean with that statement inside the block. The block's `}` is in a later
//! unit and its opener in this one or an earlier one, so the unit either
//! leaves another number of brackets open or is only indented deeper.
//!
//! Among clean alignments that preserve the first result's ordered content
//! lines, prefer one with ours plus theirs minus base blank lines. Otherwise
//! retain the first result. Slides over repeated lines can change which
//! deletions overlap, so a clean alignment alone does not imply equal content.

use super::line;
use crate::Language;

mod python;

/// Merge `texts` (base, ours, theirs) of one unit whose line merge
/// conflicts, ignoring whitespace-only changes where they clash with the
/// other side. `Some` only for a clean merge; `None` when the language is
/// not whitespace-insensitive, nothing is whitespace-only, or the merge
/// still conflicts. In Python only blank lines count ([`yield_layout`]).
/// `plain_ts` is [`layout_lang`]'s.
pub(super) fn merge(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
) -> Option<String> {
    if lang == Language::Python {
        let [b, o, t] = texts;
        let versions = [python::lines(b)?, python::lines(o)?, python::lines(t)?];
        return yield_layout(texts, versions, opts, |l| l.starts_with('#'));
    }
    let go = layout_lang(texts, lang, plain_ts)?;
    let target =
        blank_count(texts[1]) as i64 + blank_count(texts[2]) as i64 - blank_count(texts[0]) as i64;
    // Keep the first clean merge unless a later layout conserves blank
    // lines without changing any other line. Stop as soon as one fits.
    let mut result = None;
    visit_clean(texts, opts, go, |text| {
        if blank_count(&text) as i64 == target
            && result.as_deref().map_or(true, |first| {
                content_lines(first, go) == content_lines(&text, go)
            })
        {
            result = Some(text);
            return true;
        }
        result.get_or_insert(text);
        false
    });
    result.or_else(|| {
        let versions = texts.map(|text| lines(text, go));
        yield_layout(texts, versions, opts, is_comment)
    })
}

/// Bead yonk-ccmsd.10: one side removed a blank line between two statements
/// and the other side replaced both statements. A hunk that is
/// [`layout_only`] and lies inside a region (base lines the other side
/// deleted or replaced) is undone, and the line merge runs again. Undoing it
/// leaves that side's tokens as they were, so the other side's rewrite wins
/// and nothing else is decided here.
///
/// `None` when nothing is undone, when the side that would give way also
/// made a real change that touches the region, or when the merge still
/// conflicts. Both sides are judged on their original hunks, so swapping
/// them gives the same status.
///
/// `versions` are the lexed `texts`; `comment` is [`layout_only`]'s.
fn yield_layout(
    texts: [&str; 3],
    versions: [Vec<Line>; 3],
    opts: &line::MergeOptions,
    comment: fn(&str) -> bool,
) -> Option<String> {
    let [b, o, t] = versions;
    if !same_block([&b, &o, &t]) {
        return None;
    }
    let sides = [o, t];
    let hunks = [1, 2].map(|i| line::diff_hunks(texts[0], texts[i], opts.diff_algorithm));
    let layout = [0, 1].map(|me| {
        hunks[me]
            .iter()
            .map(|h| layout_only(&b, &sides[me], h, comment))
            .collect::<Vec<bool>>()
    });
    let blank = |i: usize| b.get(i).is_some_and(is_blank);
    let mut undone = false;
    let mut out = [String::new(), String::new()];
    for me in 0..2 {
        let mut new: Vec<Option<Vec<&str>>> = vec![None; hunks[me].len()];
        for ((region, _), _) in hunks[1 - me]
            .iter()
            .zip(&layout[1 - me])
            .filter(|((oa, _), &layout)| !layout && !oa.is_empty())
        {
            let mut marked = false;
            for (i, (a, _)) in hunks[me].iter().enumerate() {
                let inside = if a.is_empty() {
                    region.start < a.start && a.start < region.end
                } else {
                    a.start < region.end && region.start < a.end
                };
                if inside && layout[me][i] {
                    new[i] = Some(b.get(a.clone())?.iter().map(|l| l.raw).collect());
                    marked = true;
                }
            }
            if !marked {
                continue;
            }
            // Blank lines around the region don't separate it from a change.
            let mut grown = region.clone();
            while grown.start.checked_sub(1).is_some_and(blank) {
                grown.start -= 1;
            }
            while blank(grown.end) {
                grown.end += 1;
            }
            if hunks[me]
                .iter()
                .zip(&layout[me])
                .any(|((a, _), &layout)| !layout && touches(a, &grown))
            {
                return None;
            }
        }
        if new.iter().any(Option::is_some) {
            if !one_reading(&b, &sides[me], &hunks[me]) {
                return None;
            }
            undone = true;
        }
        out[me] = rebuild(&sides[me], &hunks[me], &new);
    }
    if !undone {
        return None;
    }
    let m = super::line_merge(texts[0], &out[0], &out[1], opts);
    m.is_clean().then_some(m.text)
}

/// A blank line whose whitespace is certain to be layout.
fn is_blank(line: &Line) -> bool {
    line.key.as_deref() == Some("")
}

/// Whether a trimmed JS, TS or Go line is a comment or ends with one.
fn is_comment(line: &str) -> bool {
    line.starts_with("//") || line.ends_with("*/")
}

/// Whether `hunk` of `side` changes only indentation, spacing or the number
/// of blank lines: every line is keyed, the non-blank lines pair up with
/// equal keys, and the code before the hunk leaves the same brackets open.
///
/// Not when a line ending or the final newline changes, nor when blank
/// lines are added or removed after a comment: that blank line can carry
/// meaning (it separates a Go build tag from the package doc, and a cgo
/// preamble or a doc comment from the code below). `comment` says whether a
/// trimmed line is one.
fn layout_only(b: &[Line], side: &[Line], (a, s): &Hunk, comment: fn(&str) -> bool) -> bool {
    let (Some(old), Some(new)) = (b.get(a.clone()), side.get(s.clone())) else {
        return false;
    };
    let crlf = |l: &Line| l.raw.ends_with("\r\n");
    let all = || old.iter().chain(new);
    let Some(first) = all().next() else {
        return false;
    };
    if !all().all(|l| l.key.is_some() && l.raw.ends_with('\n') && crlf(l) == crlf(first)) {
        return false;
    }
    let code = |v: &[Line]| v.iter().filter(|l| !is_blank(l)).count();
    let keys_match = old
        .iter()
        .filter(|l| !is_blank(l))
        .zip(new.iter().filter(|l| !is_blank(l)))
        .all(|(x, y)| x.key == y.key);
    if code(old) != code(new) || !keys_match {
        return false;
    }
    let depth = |v: &[Line], at: usize| {
        at.checked_sub(1)
            .and_then(|i| v.get(i))
            .map_or(0, |l| l.depth)
    };
    if depth(b, a.start) != depth(side, s.start) {
        return false;
    }
    let after_comment = |v: &[Line], r: &std::ops::Range<usize>| {
        r.clone().filter(|&i| is_blank(&v[i])).any(|i| {
            v[..i]
                .iter()
                .rev()
                .map(|l| l.raw.trim())
                .find(|l| !l.is_empty())
                .is_some_and(comment)
        })
    };
    // The code lines pair up, so equal lengths mean equal blank counts.
    old.len() == new.len() || !(after_comment(b, a) || after_comment(side, s))
}

/// Visit clean alignments in preference order until the visitor accepts one.
fn visit_clean(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    go: bool,
    mut accept: impl FnMut(String) -> bool,
) {
    let [b, o, t] = texts.map(|text| lines(text, go));
    if !same_block([&b, &o, &t]) {
        return;
    }
    let ho = line::diff_hunks(texts[0], texts[1], opts.diff_algorithm);
    let ht = line::diff_hunks(texts[0], texts[2], opts.diff_algorithm);
    if let Some(text) = merge_aligned(texts[0], [(&o, &ho), (&t, &ht)], &b, opts, go) {
        if accept(text) {
            return;
        }
    }
    // A deletion or insertion the diff placed next to the other side's
    // change although it could as well have gone over equal-keyed
    // neighbours: slide it there and merge again (see [`slide_deletions`]
    // and [`slide_insertions`]). One side at a time, theirs first, so ours'
    // layout wins as above; per side the deletions alone, the insertions
    // alone, then both.
    for me in [1, 0] {
        let (side, hunks, other) = [(&o, &ho, &ht), (&t, &ht, &ho)][me];
        let dels = slide_deletions(&b, hunks, other);
        let ins = slide_insertions(&b, side, hunks, other);
        let both = (!dels.is_empty() && !ins.is_empty())
            .then(|| dels.iter().chain(&ins).cloned().collect::<Vec<_>>());
        for repl in [Some(dels), Some(ins), both].into_iter().flatten() {
            if repl.is_empty() {
                continue;
            }
            let Some(slid) = splice(side, repl) else {
                continue;
            };
            let mut adjusted = [texts[1], texts[2]];
            adjusted[me] = &slid;
            let m = super::line_merge(texts[0], adjusted[0], adjusted[1], opts);
            if m.is_clean() && accept(m.text) {
                return;
            }
            let s = lines(&slid, go);
            let hs = line::diff_hunks(texts[0], &slid, opts.diff_algorithm);
            let sides: [(&[Line], &[Hunk]); 2] = if me == 0 {
                [(&s, &hs), (&t, &ht)]
            } else {
                [(&o, &ho), (&s, &hs)]
            };
            if let Some(text) = merge_aligned(texts[0], sides, &b, opts, go) {
                if accept(text) {
                    return;
                }
            }
        }
    }
}

/// Whether the unit is in the same block in every version, as far as its
/// own text shows:
///
/// - all three leave the same number of brackets open. All three, not just
///   the sides: a bracket miscounted in a regex on one side could otherwise
///   hide a block the other side opened;
/// - neither side's first code line is indented deeper than the other's.
///   Other indentation (tabs for spaces) is a change of layout.
fn same_block(versions: [&[Line]; 3]) -> bool {
    let [b, o, t] = versions.map(|v| v.last().map_or(0, |l| l.depth));
    let indent = |v: &[Line<'_>]| {
        let raw = v.iter().find(|l| l.starts_code)?.raw;
        Some(raw.chars().take_while(|&c| is_ws(c)).collect::<String>())
    };
    let deeper = match (indent(versions[1]), indent(versions[2])) {
        (Some(o), Some(t)) => o != t && (o.starts_with(&t) || t.starts_with(&o)),
        _ => false,
    };
    b == o && b == t && !deeper
}

/// Only keyed blank lines are layout. Keep even empty lines in literals.
fn content_lines(text: &str, go: bool) -> Vec<&str> {
    lines(text, go)
        .into_iter()
        .filter(|line| line.key.is_none() || !line.raw.trim().is_empty())
        .map(|line| line.raw.trim_end_matches(['\r', '\n']))
        .collect()
}

/// Lines whose entire body is blank, including lines of spaces or tabs.
fn blank_count(text: &str) -> usize {
    text.lines().filter(|line| line.trim().is_empty()).count()
}

/// Whether whitespace is layout in `lang` (`Some(go)` for JS, TS and Go)
/// and no version may hold JSX; `None` otherwise. With `plain_ts`, all three
/// versions of the `.ts` file parsed with the TypeScript grammar, which has
/// no JSX: a `</` there is in a string, a comment or a regex.
fn layout_lang(texts: [&str; 3], lang: Language, plain_ts: bool) -> Option<bool> {
    let go = lang == Language::Go;
    if !(go
        || lang == Language::JavaScript
        || lang == Language::TypeScript
        || lang == Language::Tsx)
    {
        return None;
    }
    if !go && !plain_ts && texts.iter().any(|t| may_hold_jsx(t, lang)) {
        return None;
    }
    Some(go)
}

/// Bead yonk-8pj0 (Chart.js 148c66f, `core.title.js`): ours replaces a
/// blank line with `var me = this;` and a line of tabs, and theirs edits
/// the comment line right after it. The hunk mixes a real insertion with a
/// whitespace-only change, so [`merge`] can't undo it, and the statement
/// merge sees ours' hunk touch theirs on the tab line.
///
/// Here each side is diffed against base by line *keys* (a line without a
/// key matches only itself, byte for byte), so that line pairs that differ
/// only in layout line up. Each such pair whose base line touches a change
/// of the other side (git's line diff of that side) gets base's line back.
/// The adjusted sides (ours, theirs) are, token for token, the sides they
/// came from, so a caller may hand them to another merge (the statement
/// merge) in their place. `None` when the language's whitespace is not
/// layout, a side moved the unit into or out of a block ([`same_block`]) or
/// nothing was adjusted.
pub(super) fn undo_touching(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    plain_ts: bool,
) -> Option<[String; 2]> {
    let go = layout_lang(texts, lang, plain_ts)?;
    let [b, o, t] = texts.map(|text| lines(text, go));
    if !same_block([&b, &o, &t]) {
        return None;
    }
    let sides = [o, t];
    let raw = [1, 2].map(|i| line::diff_hunks(texts[0], texts[i], opts.diff_algorithm));
    let keyed_b = keyed_text(&b);
    let mut changed = false;
    let mut out = [String::new(), String::new()];
    for me in 0..2 {
        let side = &sides[me];
        let other = &raw[1 - me];
        let keyed = line::diff_hunks(&keyed_b, &keyed_text(side), opts.diff_algorithm);
        // Walk the line pairs the keyed diff matched (between its hunks).
        let (mut i, mut j) = (0, 0);
        let mut repl: Vec<(std::ops::Range<usize>, String)> = Vec::new();
        let pairs = |i0: usize, j0: usize, n: usize, repl: &mut Vec<_>| {
            for k in 0..n {
                let (Some(x), Some(y)) = (b.get(i0 + k), side.get(j0 + k)) else {
                    continue;
                };
                // Never move a final newline or change a line ending: only
                // lines that end alike.
                let ends = |l: &str| (l.ends_with('\n'), l.ends_with("\r\n"));
                if x.raw == y.raw || ends(x.raw) != ends(y.raw) {
                    continue;
                }
                let at = i0 + k..i0 + k + 1;
                if other.iter().any(|(oa, _)| touches(&at, oa)) {
                    repl.push((j0 + k..j0 + k + 1, x.raw.to_owned()));
                }
            }
        };
        for (a, s) in &keyed {
            pairs(i, j, a.start - i, &mut repl);
            (i, j) = (a.end, s.end);
        }
        pairs(i, j, b.len().saturating_sub(i), &mut repl);
        if repl.is_empty() {
            out[me] = texts[me + 1].to_owned();
        } else {
            if !one_reading(&b, side, &keyed) {
                return None;
            }
            changed = true;
            out[me] = splice(side, repl)?;
        }
    }
    changed.then_some(out)
}

/// The keys of `lines` (raw text for a line without one) run together with
/// all whitespace dropped: the same however the lines are split or spaced.
fn squashed(lines: &[Line]) -> String {
    lines
        .iter()
        .flat_map(|l| l.key.as_deref().unwrap_or(l.raw).chars())
        .filter(|c| !c.is_whitespace())
        .collect()
}

/// Whether the keyed diff `hunks` of `b` and `side` can only be read one
/// way (bead yonk-9m2k). A side that re-spaces one of two equal statements
/// and splits or joins lines around it diffs as "insert a copy before,
/// delete the original after". Undoing lines of that would move the other
/// side's insertion past the wrong duplicate, a false clean merge. So a
/// hunk that is more than a change of layout in place must not delete text
/// the side still holds (as a whole, or any one line of it), nor insert
/// text base already held. A layout-only side has base's squashed text, so
/// every hunk of it that shifts the pairing is caught here.
fn one_reading(b: &[Line], side: &[Line], hunks: &[Hunk]) -> bool {
    let (all_b, all_side) = (squashed(b), squashed(side));
    hunks.iter().all(|(a, s)| {
        let old = b.get(a.clone()).unwrap_or_default();
        let del = squashed(old);
        let ins = squashed(side.get(s.clone()).unwrap_or_default());
        if del == ins {
            return true;
        }
        // A deleted line with a name in it that the side still holds, even
        // when a really deleted neighbour hides it in `del`.
        let kept = old.iter().any(|l| {
            let line = squashed(std::slice::from_ref(l));
            line.chars()
                .any(|c| c.is_alphanumeric() || "_$".contains(c))
                && all_side.contains(&line)
        });
        !(!del.is_empty() && all_side.contains(&del)
            || kept
            || !ins.is_empty() && all_b.contains(&ins))
    })
}

/// `lines` as one line each of their key (`k` prefix) or, for a line
/// without one, their raw text (`r` prefix), for a line diff by keys.
fn keyed_text(lines: &[Line]) -> String {
    let mut out = String::new();
    for l in lines {
        match &l.key {
            Some(k) => {
                out.push('k');
                out.push_str(k);
            }
            None => {
                out.push('r');
                out.push_str(l.raw.trim_end_matches('\n'));
            }
        }
        out.push('\n');
    }
    out
}

/// [`merge`] for one alignment of the sides: undo or align their
/// whitespace-only hunks and line-merge again; `Some` only when clean.
fn merge_aligned<'a>(
    base: &str,
    [(o, ho), (t, ht)]: [(&[Line<'a>], &[Hunk]); 2],
    b: &[Line<'a>],
    opts: &line::MergeOptions,
    go: bool,
) -> Option<String> {
    let ws_only = |side: &[Line], (a, s): &Hunk| {
        let (old, new) = (&b[a.clone()], &side[s.clone()]);
        same(old, new) || relaid(old, new, go)
    };
    let ours_ws: Vec<bool> = ho.iter().map(|h| ws_only(o, h)).collect();
    let theirs_ws: Vec<bool> = ht.iter().map(|h| ws_only(t, h)).collect();

    // Theirs: undo a whitespace-only hunk that touches any change of ours;
    // take ours' lines for a hunk that changed the same base lines to lines
    // with the same keys.
    let mut theirs_new: Vec<Option<Vec<&str>>> = vec![None; ht.len()];
    for (i, (a, s)) in ht.iter().enumerate() {
        if theirs_ws[i] && ho.iter().any(|(oa, _)| touches(a, oa)) {
            theirs_new[i] = Some(b[a.clone()].iter().map(|l| l.raw).collect());
        } else if let Some((_, os)) = ho
            .iter()
            .find(|(oa, os)| oa == a && same(&o[os.clone()], &t[s.clone()]))
        {
            theirs_new[i] = Some(o[os.clone()].iter().map(|l| l.raw).collect());
        }
    }
    // Ours: undo a whitespace-only hunk that touches a real change of
    // theirs (when both are whitespace-only, theirs was undone above).
    let mut ours_new: Vec<Option<Vec<&str>>> = vec![None; ho.len()];
    for (i, (a, _)) in ho.iter().enumerate() {
        let clashes = ht
            .iter()
            .zip(&theirs_ws)
            .any(|((ta, _), &ws)| !ws && touches(a, ta));
        if ours_ws[i] && clashes {
            ours_new[i] = Some(b[a.clone()].iter().map(|l| l.raw).collect());
        }
    }
    if ours_new.iter().chain(&theirs_new).all(Option::is_none) {
        return None;
    }
    if let Some(text) = merge_keeping_joins(
        base,
        [
            (o, ho, &ours_new, &ours_ws),
            (t, ht, &theirs_new, &theirs_ws),
        ],
        opts,
        go,
    ) {
        return Some(text);
    }
    let ours = rebuild(o, ho, &ours_new);
    let theirs = rebuild(t, ht, &theirs_new);
    let m = super::line_merge(base, &ours, &theirs, opts);
    m.is_clean().then_some(m.text)
}

/// Bead yonk-o9vv (Chart.js 924a5d0, `core.legend.js`): base has a line
/// of tabs and then an empty line; ours deletes the empty line, theirs the
/// tab line. Both mean "drop one blank line", but the line merge sees two
/// adjacent deletions and conflicts. A pure deletion of `side` that touches
/// a change of `other` is slid down or up past base lines that key the same
/// as the lines it deletes (the classic diff slide, with keys for lines),
/// to the nearest place where it either deletes exactly the base lines a
/// deletion of `other` deletes or touches no change of `other`. The slid
/// side holds, line for line, lines with the same keys as `side` (only
/// whitespace changes), so merging it means the same. The slide never
/// passes over a base line `other` changed, nor over a point inside the
/// window where `other` inserts (which of the equal lines `other` meant is
/// unknowable), except for the exact matching deletion. The replacements
/// for `side`'s lines ([`splice`]); empty when no deletion needs or allows
/// a slide.
fn slide_deletions(
    b: &[Line],
    hunks: &[Hunk],
    other: &[Hunk],
) -> Vec<(std::ops::Range<usize>, String)> {
    let eq = |x: &Line, y: &Line| x.raw == y.raw || (x.key.is_some() && x.key == y.key);
    let fits = |r: &std::ops::Range<usize>| {
        !other.iter().any(|(oa, _)| touches(r, oa))
            || other.iter().any(|(oa, os)| oa == r && os.is_empty())
    };
    // Sliding `a` to `r` passes over base lines `a.start.min(r.start)..
    // a.end.max(r.end)`: `other` must not change any of them nor insert
    // strictly inside, except by the exact matching deletion.
    let clear = |a: &std::ops::Range<usize>, r: &std::ops::Range<usize>| {
        let (lo, hi) = (a.start.min(r.start), a.end.max(r.end));
        other.iter().all(|(oa, os)| {
            if oa == r && os.is_empty() {
                true
            } else if oa.is_empty() {
                oa.start <= lo || oa.start >= hi
            } else {
                oa.end <= lo || oa.start >= hi
            }
        })
    };
    let mut repl: Vec<(std::ops::Range<usize>, String)> = Vec::new();
    for (i, (a, s)) in hunks.iter().enumerate() {
        if !s.is_empty() || a.is_empty() || fits(a) {
            continue;
        }
        // How far this deletion may move without crossing another hunk of
        // `side`, so the side lines it moves over are base lines.
        let below = hunks.get(i + 1).map_or(b.len(), |(na, _)| na.start);
        let above = i.checked_sub(1).map_or(0, |p| hunks[p].0.end);
        let mut found = None;
        for k in 1..=a.len().max(b.len()) {
            let down = a.end + k <= below && (0..k).all(|j| eq(&b[a.start + j], &b[a.end + j]));
            let up = a.start >= above + k && (1..=k).all(|j| eq(&b[a.start - j], &b[a.end - j]));
            if !down && !up {
                break;
            }
            let (dr, ur) = (
                a.start + k..a.end + k,
                a.start.wrapping_sub(k)..a.end.wrapping_sub(k),
            );
            if down && fits(&dr) && clear(a, &dr) {
                let lines = &b[a.start..a.start + k];
                found = Some((s.start..s.start + k, lines));
                break;
            }
            if up && fits(&ur) && clear(a, &ur) {
                let lines = &b[a.end - k..a.end];
                found = Some((s.start - k..s.start, lines));
                break;
            }
        }
        if let Some((range, lines)) = found {
            repl.push((range, lines.iter().map(|l| l.raw).collect()));
        }
    }
    repl
}

/// Bead yonk-d0ai: [`slide_deletions`] for pure insertions. A side that
/// inserts an empty line before a base line of only tabs (or `x( 1 );`
/// before `x(1);`) next to the other side's edit conflicts, although
/// inserting it after that line, past the edit, is the same change give or
/// take whitespace. A pure insertion of `side` that touches a change of
/// `other` is slid down or up past base lines that key the same as the
/// inserted lines (the classic diff slide: the region of inserted and
/// passed-over lines repeats with the insertion's length), to the nearest
/// insertion point that touches no change of `other`.
///
/// Stricter than the deletion slide, since an insertion has no lines of its
/// own to anchor it: every line of the region must have a key (so moving
/// lines can't change how the lexer reads the lines after them), and the
/// slide never passes over a base line `other` changed, nor over a point
/// where `other` inserts (which of two equal lines the other side meant is
/// unknowable; that stays a conflict). The region is rewritten as base's
/// lines then the inserted lines, rotated (or the reverse, sliding up), so
/// `side`'s inserted text is kept and the lines it passes over are base's
/// byte for byte; each new line keys the same as the line it replaces.
/// The replacements for `side`'s lines ([`splice`]); empty when no
/// insertion needs or allows a slide.
fn slide_insertions(
    b: &[Line],
    side: &[Line],
    hunks: &[Hunk],
    other: &[Hunk],
) -> Vec<(std::ops::Range<usize>, String)> {
    let keyed = |x: &Line, y: &Line| x.key.is_some() && x.key == y.key;
    let mut repl = Vec::new();
    for (i, (a, s)) in hunks.iter().enumerate() {
        let (p, n) = (a.start, s.len());
        if !a.is_empty()
            || n == 0
            || !other.iter().any(|(oa, _)| touches(a, oa))
            || !side
                .get(s.clone())
                .is_some_and(|ins| ins.iter().all(|l| l.key.is_some()))
        {
            continue;
        }
        // Insertion point `to` is clear: no change of `other` touches it,
        // and between `p` and `to` other changes no base line and inserts
        // nothing.
        let clear = |to: usize| {
            let (lo, hi) = (p.min(to), p.max(to));
            other.iter().all(|(oa, _)| {
                if oa.is_empty() {
                    oa.start < lo || oa.start > hi
                } else {
                    (oa.end <= lo || oa.start >= hi) && !(oa.start <= to && to <= oa.end)
                }
            })
        };
        // How far the insertion may move without crossing another hunk of
        // `side`, so the side lines it moves over are base lines.
        let below = hunks.get(i + 1).map_or(b.len(), |(na, _)| na.start);
        let above = i.checked_sub(1).map_or(0, |q| hunks[q].0.end);
        let pair = |si: Option<usize>, bi: Option<usize>| match (si, bi) {
            (Some(si), Some(bi)) => match (side.get(si), b.get(bi)) {
                (Some(x), Some(y)) => keyed(x, y),
                _ => false,
            },
            _ => false,
        };
        let (mut down, mut up) = (true, true);
        let mut found: Option<(std::ops::Range<usize>, Vec<&Line>)> = None;
        for k in 1.. {
            // Down by k: inserted line k-1 keys as base line p+k-1. Up by
            // k: the line k before the insertion's end keys as base p-k.
            down = down && p + k <= below && pair(Some(s.start + k - 1), Some(p + k - 1));
            up = up && p >= above + k && pair(s.end.checked_sub(k), p.checked_sub(k));
            if !down && !up {
                break;
            }
            // The inserted lines, rotated by `r`.
            let rot = |r: usize| (0..n).filter_map(move |j| side.get(s.start + (j + r) % n));
            if down && clear(p + k) {
                let new = b.get(p..p + k).into_iter().flatten().chain(rot(k % n));
                found = Some((s.start..s.end + k, new.collect()));
                break;
            }
            if up && clear(p - k) {
                let passed = b.get(p - k..p).into_iter().flatten();
                let new = rot(n - k % n).chain(passed);
                found = s.start.checked_sub(k).map(|st| (st..s.end, new.collect()));
                break;
            }
        }
        let Some((range, new)) = found else { continue };
        // Belt and braces: the rewritten region keys line for line as the
        // region it replaces.
        let old = side.get(range.clone()).unwrap_or_default();
        if new.len() == old.len() && new.iter().zip(old).all(|(x, y)| keyed(x, y)) {
            repl.push((range, new.iter().map(|l| l.raw).collect()));
        }
    }
    repl
}

type Hunk = (std::ops::Range<usize>, std::ops::Range<usize>);

/// One side for [`merge_keeping_joins`]: its lines, its hunks against base,
/// the replacements [`merge`] chose for them, and which hunks are
/// whitespace-only.
type Side<'s, 'a> = (
    &'s [Line<'a>],
    &'s [Hunk],
    &'s [Option<Vec<&'a str>>],
    &'s [bool],
);

/// Bead yonk-nvpg: a side that joined base lines onto one line keeps its
/// layout when the other side edited inside those lines. Instead of undoing
/// the join (base layout back), the other side's version of the joined
/// lines is joined the same way ([`rejoin`]) and both sides get that line.
/// `None` when no join qualifies or the merge isn't clean; [`merge`] then
/// undoes the joins as before.
fn merge_keeping_joins(
    base: &str,
    sides: [Side<'_, '_>; 2],
    opts: &line::MergeOptions,
    go: bool,
) -> Option<String> {
    // Per side: (range of that side's lines, replacement text).
    let mut repl: [Vec<(std::ops::Range<usize>, String)>; 2] = [Vec::new(), Vec::new()];
    let mut joins = 0;
    for me in 0..2 {
        let (lines, hunks, new, ws) = sides[me];
        let (other, other_hunks, _, _) = sides[1 - me];
        for (i, (a, s)) in hunks.iter().enumerate() {
            let Some(n) = &new[i] else { continue };
            // `n` is base's lines (an undone hunk) when it has as many
            // lines as `a`; the other kind of replacement has `s.len()`.
            let undone_join = ws[i] && s.len() == 1 && n.len() == a.len();
            match undone_join
                .then(|| rejoin(a, &lines[s.start], other, other_hunks, go))
                .flatten()
            {
                Some((range, text)) => {
                    repl[me].push((s.clone(), text.clone()));
                    repl[1 - me].push((range, text));
                    joins += 1;
                }
                None => repl[me].push((s.clone(), n.concat())),
            }
        }
    }
    if joins == 0 {
        return None;
    }
    let [o, t] = [0, 1].map(|me| splice(sides[me].0, std::mem::take(&mut repl[me])));
    let m = super::line_merge(base, &o?, &t?, opts);
    m.is_clean().then_some(m.text)
}

/// The joined line for a join of base lines `a` onto `joined` (one line)
/// when the other side edited inside `a`: the other side's lines for `a`,
/// joined onto one line with `joined`'s indent and line ending. `None`
/// unless every change of the other side that touches `a` lies inside it,
/// the other side still has at least two lines there, every line break
/// between them is layout ([`joined`]) and the new line keys the same.
fn rejoin(
    a: &std::ops::Range<usize>,
    joined_line: &Line,
    other: &[Line],
    other_hunks: &[Hunk],
    go: bool,
) -> Option<(std::ops::Range<usize>, String)> {
    if a.len() < 2 {
        return None;
    }
    let mut inside = false;
    for (oa, _) in other_hunks.iter().filter(|(oa, _)| touches(a, oa)) {
        let within = if oa.is_empty() {
            a.start < oa.start && oa.end < a.end
        } else {
            a.start <= oa.start && oa.end <= a.end
        };
        if !within {
            return None;
        }
        inside = true;
    }
    if !inside {
        return None;
    }
    // A base line index outside every hunk's interior, on the other side.
    let map = |x: usize| {
        other_hunks
            .iter()
            .rev()
            .find(|(oa, _)| oa.end <= x)
            .map_or(x, |(oa, os)| os.end + (x - oa.end))
    };
    let range = map(a.start)..map(a.end);
    let region = other.get(range.clone())?;
    if region.len() < 2 {
        return None;
    }
    let want = joined(region, go)?;
    let raw = joined_line.raw;
    let body = raw.trim_end_matches(['\n', '\r']);
    let mut text: String = body.chars().take_while(|&c| is_ws(c)).collect();
    let indent = text.len();
    for part in region
        .iter()
        .map(|l| l.raw.trim_matches(|c| is_ws(c) || c == '\n'))
    {
        if part.is_empty() {
            continue;
        }
        let tight = text[indent..].ends_with(['(', '[', '.'])
            || part.starts_with([')', ']', '.', ',', ';']);
        if text.len() > indent && !tight {
            text.push(' ');
        }
        text.push_str(part);
    }
    text.push_str(&raw[body.len()..]);
    match lines(&text, go).as_slice() {
        [l] if l.key.as_deref() == Some(want.as_str()) => Some((range, text)),
        _ => None,
    }
}

/// `side`'s text with each range of lines swapped for its text; `None` when
/// two ranges overlap.
fn splice(side: &[Line], mut repl: Vec<(std::ops::Range<usize>, String)>) -> Option<String> {
    repl.sort_by_key(|(r, _)| (r.start, r.end));
    let mut out = String::new();
    let mut at = 0;
    for (r, text) in &repl {
        if r.start < at {
            return None;
        }
        side.get(at..r.start)?
            .iter()
            .for_each(|l| out.push_str(l.raw));
        out.push_str(text);
        at = r.end;
    }
    side.get(at..)?.iter().for_each(|l| out.push_str(l.raw));
    Some(out)
}

/// Two base ranges overlap or are adjacent: the line merge would put
/// changes to them in one conflict.
fn touches(a: &std::ops::Range<usize>, b: &std::ops::Range<usize>) -> bool {
    a.start <= b.end && b.start <= a.end
}

/// `side`'s text with the hunks that have a replacement swapped for it.
fn rebuild(side: &[Line], hunks: &[Hunk], new: &[Option<Vec<&str>>]) -> String {
    let mut out = String::new();
    let mut at = 0;
    for ((_, s), n) in hunks.iter().zip(new) {
        let Some(n) = n else { continue };
        side[at..s.start].iter().for_each(|l| out.push_str(l.raw));
        n.iter().for_each(|l| out.push_str(l));
        at = s.end;
    }
    side[at..].iter().for_each(|l| out.push_str(l.raw));
    out
}

/// Same lines, one for one: byte for byte, or with equal keys.
fn same(a: &[Line], b: &[Line]) -> bool {
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .all(|(x, y)| x.raw == y.raw || (x.key.is_some() && x.key == y.key))
}

/// The same tokens laid out over a different number of lines: every line
/// of both ranges has a key and no line comment or block comment start
/// before its last line, the joined keys are equal, and each line break in
/// either range is layout ([`break_is_layout`]).
fn relaid(a: &[Line], b: &[Line], go: bool) -> bool {
    if a.is_empty() || b.is_empty() {
        return false;
    }
    match (joined(a, go), joined(b, go)) {
        (Some(x), Some(y)) => x == y,
        _ => false,
    }
}

/// The keys of `lines` joined as one line would be keyed, or `None` when a
/// line has no key, a line break is not provably layout, or a line before
/// the last holds a comment (joining would comment out what follows).
fn joined(lines: &[Line], go: bool) -> Option<String> {
    let keys: Vec<&str> = lines
        .iter()
        .map(|l| l.key.as_deref())
        .collect::<Option<Vec<_>>>()?
        .into_iter()
        .filter(|k| !k.is_empty())
        .collect();
    let mut out = String::new();
    for (i, k) in keys.iter().enumerate() {
        if let Some(next) = keys.get(i + 1) {
            if k.contains("//") || k.contains("/*") || !break_is_layout(k, next, go) {
                return None;
            }
        }
        if let Some(c) = k.chars().next() {
            if keep_space(&out, c) {
                out.push(' ');
            }
        }
        out.push_str(k);
    }
    Some(out)
}

/// Whether a line break between keyed lines `prev` and `next` is layout:
/// removing or adding it can't change where a statement ends.
///
/// Go inserts a semicolon after a line whose last token is an identifier, a
/// literal, `break`, `continue`, `fallthrough`, `return`, `++`, `--`, `)`,
/// `]` or `}`, so the break is layout only after anything else (an
/// operator, `,`, `(`, `[`, `{`, `.`).
///
/// JS inserts one only where the next token could not continue, so a break
/// that both versions parse with means the same, except in the restricted
/// productions: `return`, `throw`, `break`, `continue`, `yield` (and
/// `async`, `let`, `await`) before a break, `++` or `--` on either side of
/// it. On top of that the break must be one that can't end a statement at
/// all: after an operator, `,`, `(`, `[`, `{` or `.`; before an operator,
/// `.`, `,`, `)`, `]`, `}`, `?` or `:`; or after the `)` of an `if`, `for`
/// or `while` header and after `else` or `do`.
///
/// In TS a `>` may close type arguments instead: `x = a<b>`, a break and
/// `c();` are two statements, but on one line they are a comparison. A `<`
/// may open type parameters: `a: Foo`, a break and `<T>(x): void` are two
/// members. So a break after a `>` (not `=>`) or before a `<` is never layout.
fn break_is_layout(prev: &str, next: &str, go: bool) -> bool {
    let (Some(last), Some(first)) = (prev.chars().last(), next.chars().next()) else {
        return false;
    };
    if prev.ends_with("++") || prev.ends_with("--") {
        return false;
    }
    let op = |c: char| "+-*/%<>=&|^!~?:".contains(c);
    let opens = |c: char| op(c) || ",([{.".contains(c);
    if go {
        return opens(last);
    }
    if next.starts_with("++") || next.starts_with("--") {
        return false;
    }
    // Type arguments or parameters, not operators, for all we know.
    if (last == '>' && !prev.ends_with("=>")) || first == '<' {
        return false;
    }
    let word_end = prev
        .rsplit(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .next()
        .unwrap_or("");
    if [
        "return", "throw", "break", "continue", "yield", "async", "let", "await",
    ]
    .contains(&word_end)
    {
        return false;
    }
    // The whole line is `if (...)`, `for (...)` or `while (...)`: the `(`
    // after the keyword closes at the end. Strings are skipped (a key keeps
    // them verbatim, and the line has no template literal or regex).
    let header = || {
        let Some(rest) = ["if", "for", "while"]
            .iter()
            .find_map(|w| prev.strip_prefix(w))
            .map(str::trim_start)
        else {
            return false;
        };
        if !rest.starts_with('(') {
            return false;
        }
        let mut depth = 0usize;
        let mut quote: Option<char> = None;
        let mut escaped = false;
        for (i, c) in rest.char_indices() {
            if let Some(q) = quote {
                if escaped {
                    escaped = false;
                } else if c == '\\' {
                    escaped = true;
                } else if c == q {
                    quote = None;
                }
                continue;
            }
            match c {
                '\'' | '"' => quote = Some(c),
                '(' => depth += 1,
                ')' => {
                    depth = match depth.checked_sub(1) {
                        Some(d) => d,
                        None => return false,
                    };
                    if depth == 0 {
                        return i + 1 == rest.len();
                    }
                }
                _ => {}
            }
        }
        false
    };
    // `!` and `~` start a new expression, so ASI may end the line before.
    let continues = op(first) && first != '!' && first != '~';
    opens(last)
        || continues
        || ".,)]}".contains(first)
        || header()
        || prev == "else"
        || prev == "}else"
        || prev == "do"
}

/// One line (with its line ending) and its whitespace-insensitive key, if
/// it has one.
struct Line<'a> {
    raw: &'a str,
    /// The line's tokens with layout whitespace dropped; `None` when its
    /// whitespace may be content.
    key: Option<String>,
    /// Brackets open at the end of the line, counted from the start of the
    /// text: negative when it closes more than it opens. Only those in code
    /// count, not the `${` and `}` around a substitution.
    depth: i64,
    /// The line's first token is code: not blank, not a comment, and not
    /// inside a string, comment or template that started above.
    starts_code: bool,
}

/// Whether `text` may hold JSX, where whitespace in text is content.
/// Generous on purpose: in JS and TSX a generic (`Array<string>`) counts too.
///
/// TypeScript needs the check as well, since a `.ts` file that doesn't parse
/// is retried as TSX. Generics are everywhere there, so look for what only
/// JSX has: every element and fragment holds a `</` or a `/>`, perhaps with
/// whitespace inside. One in a string or comment counts too, which only
/// leaves a conflict.
fn may_hold_jsx(text: &str, lang: Language) -> bool {
    if lang == Language::TypeScript {
        return text.char_indices().any(|(i, c)| {
            let then = |want: char| text[i + 1..].trim_start().starts_with(want);
            (c == '<' && then('/')) || (c == '/' && then('>'))
        });
    }
    let bytes = text.as_bytes();
    bytes.windows(2).any(|w| {
        (w[0] == b'<' && (w[1].is_ascii_alphabetic() || w[1] == b'/' || w[1] == b'>'))
            || (w[0] == b'/' && w[1] == b'>')
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Code,
    Str(char),
    Block,
    Template,
}

/// Lex `text` line by line and key each line (see the module docs).
fn lines(text: &str, go: bool) -> Vec<Line<'_>> {
    let mut mode = Mode::Code;
    // Open `${` substitutions of JS template literals: brace depth in each.
    let mut subst: Vec<u32> = Vec::new();
    let mut poisoned = false;
    let mut depth = 0i64;
    let mut out = Vec::new();
    for raw in text.split_inclusive('\n') {
        let body = raw.trim_end_matches(['\n', '\r']);
        let mut safe = !poisoned && mode == Mode::Code && subst.is_empty();
        let first = body.trim_start_matches(is_ws);
        let starts_code = mode == Mode::Code
            && subst.is_empty()
            && !(first.is_empty() || first.starts_with("//") || first.starts_with("/*"));
        let mut key = String::with_capacity(body.len());
        let mut pending_ws = false;
        let chars: Vec<char> = body.chars().collect();
        let mut i = 0;
        while i < chars.len() {
            let c = chars[i];
            let next = chars.get(i + 1).copied();
            match mode {
                Mode::Str(q) => {
                    key.push(c);
                    if c == '\\' {
                        if let Some(n) = next {
                            key.push(n);
                            i += 1;
                        }
                    } else if c == q {
                        mode = Mode::Code;
                    }
                }
                Mode::Block => {
                    key.push(c);
                    if c == '*' && next == Some('/') {
                        key.push('/');
                        i += 1;
                        mode = Mode::Code;
                    }
                }
                Mode::Template => {
                    safe = false;
                    if c == '\\' && !go {
                        i += 1;
                    } else if c == '`' {
                        mode = Mode::Code;
                    } else if !go && c == '$' && next == Some('{') {
                        i += 1;
                        subst.push(0);
                        mode = Mode::Code;
                    }
                }
                Mode::Code if is_ws(c) => pending_ws = true,
                Mode::Code => {
                    if pending_ws {
                        if keep_space(&key, c) {
                            key.push(' ');
                        }
                        pending_ws = false;
                    }
                    match c {
                        '/' if next == Some('/') => {
                            // A line comment: the rest of the line, verbatim.
                            key.extend(&chars[i..]);
                            let trimmed = key.trim_end_matches(is_ws).len();
                            key.truncate(trimmed);
                            break;
                        }
                        '/' if next == Some('*') => {
                            key.push_str("/*");
                            i += 1;
                            mode = Mode::Block;
                        }
                        '/' if !go => {
                            // Division or a regex: can't tell without a
                            // parser, and a regex's spaces are content.
                            safe = false;
                            let rest = &chars[i + 1..];
                            let opens = rest.iter().any(|&r| matches!(r, '\'' | '"' | '`'))
                                || rest.windows(2).any(|w| w == ['/', '*']);
                            if opens || !subst.is_empty() {
                                poisoned = true;
                            }
                            key.push(c);
                        }
                        '\'' | '"' => {
                            key.push(c);
                            mode = Mode::Str(c);
                        }
                        '`' => {
                            safe = false;
                            mode = Mode::Template;
                        }
                        '{' if !subst.is_empty() => {
                            if let Some(d) = subst.last_mut() {
                                *d += 1;
                            }
                            depth += 1;
                            key.push(c);
                        }
                        '}' if !subst.is_empty() => {
                            match subst.last_mut() {
                                Some(0) => {
                                    subst.pop();
                                    mode = Mode::Template;
                                }
                                Some(d) => {
                                    *d -= 1;
                                    depth -= 1;
                                }
                                None => {}
                            }
                            key.push(c);
                        }
                        _ => {
                            match c {
                                '(' | '[' | '{' => depth += 1,
                                ')' | ']' | '}' => depth -= 1,
                                _ => {}
                            }
                            key.push(c);
                        }
                    }
                }
            }
            i += 1;
        }
        if let Mode::Str(_) = mode {
            // An unterminated quote: a JS line continuation, or broken code.
            // Either way the line's whitespace may be content.
            safe = false;
            if !body.ends_with('\\') {
                mode = Mode::Code;
            }
        }
        if mode != Mode::Code || !subst.is_empty() || poisoned {
            safe = false;
        }
        out.push(Line {
            raw,
            key: safe.then_some(key),
            depth,
            starts_code,
        });
    }
    out
}

fn is_ws(c: char) -> bool {
    matches!(c, ' ' | '\t' | '\r' | '\x0b' | '\x0c')
}

#[derive(PartialEq, Eq)]
enum Class {
    Word,
    Op,
    Delim,
}

fn class(c: char) -> Class {
    match c {
        '(' | ')' | '[' | ']' | '{' | '}' | ',' | ';' => Class::Delim,
        '+' | '-' | '*' | '/' | '%' | '<' | '>' | '=' | '&' | '|' | '^' | '!' | '~' | '?' | ':'
        | '.' => Class::Op,
        _ => Class::Word,
    }
}

/// Whether a run of whitespace between the key so far, `prev`, and `c`
/// must stay (as one space): between two words (`return x`) and two
/// operators (`+ +`, `< -`). Next to a bracket, `,` or `;`, or between a
/// word and another operator, it is layout.
///
/// Next to a `.` it is layout too (`q\n  .then(f)` keys as `q.then(f)`,
/// bead yonk-amj1), except where a number is involved: `1 .toString()` is
/// not `1.toString()` (the `.` would join the number), nor `x. 5` `x.5`,
/// so the space stays after a word that starts with a digit, around a `.`
/// that follows a digit, and before a digit.
fn keep_space(prev: &str, c: char) -> bool {
    let Some(p) = prev.chars().last() else {
        return false;
    };
    // The trailing run of identifier or number characters of `s`.
    let word = |s: &str| {
        let start = s
            .char_indices()
            .rev()
            .take_while(|&(_, ch)| ch.is_alphanumeric() || ch == '_' || ch == '$')
            .last()
            .map_or(s.len(), |(i, _)| i);
        s[start..].starts_with(|ch: char| ch.is_ascii_digit())
    };
    match (class(p), class(c)) {
        (Class::Delim, _) | (_, Class::Delim) => false,
        (Class::Word, Class::Op) => c == '.' && word(prev),
        (Class::Op, Class::Word) => {
            p == '.' && (c.is_ascii_digit() || word(&prev[..prev.len() - 1]))
        }
        _ => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(line: &str, go: bool) -> Option<String> {
        lines(line, go).pop().and_then(|l| l.key)
    }

    #[test]
    fn keys_drop_layout_whitespace_only() {
        let js = |l: &str| key(l, false);
        assert_eq!(
            js("  var str = Array(1024 *  2).join( '-' );  \n"),
            js("var str=Array(1024*2).join('-');")
        );
        // Words and operator pairs keep one space.
        assert_ne!(js("return x;"), js("returnx;"));
        assert_ne!(js("a + +b;"), js("a ++b;"));
        assert_ne!(js("a - -b;"), js("a --b;"));
        assert_eq!(js("a  +  +b;"), js("a+ +b;"));
        assert_ne!(js("x = 1 .toString();"), js("x = 1.toString();"));
        // Bead yonk-amj1: a space next to a `.` is layout, unless a number
        // is involved.
        assert_eq!(js("p = q .then(f);"), js("p = q.then(f);"));
        assert_eq!(js("p = q. then(f);"), js("p = q.then(f);"));
        assert_eq!(js("p = a1 .b;"), js("p = a1.b;"));
        assert_eq!(js("p = 'a' .length;"), js("p = 'a'.length;"));
        assert_eq!(js("f(... args);"), js("f(...args);"));
        assert_ne!(js("x = 1.5 .toFixed(2);"), js("x = 1.5.toFixed(2);"));
        assert_ne!(js("x = 0x1f .y;"), js("x = 0x1f.y;"));
        assert_ne!(js("x = 1. e5;"), js("x = 1.e5;"));
        assert_ne!(js("x = y. 5;"), js("x = y.5;"));
        assert_ne!(js("x = a ?. b;"), js("x = a ? .b;"));
        assert_eq!(js("x = 1.e5 .y;"), js("x = 1.e5.y;"));
        assert_eq!(js("x = y .5;"), js("x = y.5;"));
        assert_eq!(key("x := a .b", true), key("x := a.b", true));
        assert_ne!(key("x := 1 .b", true), key("x := 1.b", true));
        // Go's `<-` is not `< -`, nor `&^` `& ^`.
        assert_ne!(key("x := a < -b", true), key("x := a <-b", true));
        assert_ne!(key("x := a & ^b", true), key("x := a &^b", true));
    }

    #[test]
    fn whitespace_in_strings_and_comments_is_content() {
        let js = |l: &str| key(l, false);
        assert_ne!(js("f('a b');"), js("f('ab');"));
        assert_ne!(js("f(\"a  b\");"), js("f(\"a b\");"));
        assert_ne!(js("f('a\\' b');"), js("f('a\\'b');"));
        assert_ne!(js("x(); // a  b"), js("x(); // a b"));
        assert_eq!(js("x();   // a b   "), js("x(); // a b"));
        assert_ne!(js("x(/* a  b */);"), js("x(/* a b */);"));
        assert_ne!(
            key("//go:build linux", true),
            key("// go:build linux", true)
        );
    }

    #[test]
    fn unsure_lines_have_no_key() {
        // Template literals and Go raw strings.
        assert_eq!(key("x = `a  b`;", false), None);
        assert_eq!(key("x := `a  b`", true), None);
        // A JS `/` may start a regex.
        assert_eq!(key("x = s.replace(/a  b/, '');", false), None);
        assert_eq!(key("x = a / b;", false), None);
        // Go has no regex literals.
        assert!(key("x := a / b", true).is_some());
        // An unterminated quote.
        assert_eq!(key("x = 'a  \\", false), None);
    }

    #[test]
    fn lines_inside_multiline_literals_and_comments_have_no_key() {
        let text = "a();\nx = `\n  a  b\n`;\n/*\n  c  d\n*/\ny = `${f(`\n  e  f\n`)}`;\nz();\n";
        let keyed: Vec<bool> = lines(text, false).iter().map(|l| l.key.is_some()).collect();
        assert_eq!(
            keyed,
            [true, false, false, false, false, false, false, false, false, false, true]
        );
        let go = "a()\nx := `\n  a  b\n`\nb()\n";
        let keyed: Vec<bool> = lines(go, true).iter().map(|l| l.key.is_some()).collect();
        assert_eq!(keyed, [true, false, false, false, true]);
    }

    #[test]
    fn a_regex_that_may_open_a_string_poisons_the_rest() {
        let text = "a();\nx = /\"/; y = `\n  a  b\n`;\nz();\n";
        assert!(lines(text, false).iter().skip(1).all(|l| l.key.is_none()));
        // A plain division only costs its own line.
        let text = "a();\nx = a / b;\nz();\n";
        let keyed: Vec<bool> = lines(text, false).iter().map(|l| l.key.is_some()).collect();
        assert_eq!(keyed, [true, false, true]);
    }

    const BASE: &str =
        "function f(req, res) {\n  var str = Array(1024 * 2).join('-');\n  res.send(str);\n}\n";
    const OURS: &str =
        "function f(req, res) {\n  var str = Array(1000).join('-');\n  res.send(str);\n}\n";
    const THEIRS: &str =
        "function f(req, res) {\n  var str = Array(1024 *  2).join( '-' );\n  res.send(str);\n}\n";

    fn run(texts: [&str; 3], lang: Language) -> Option<String> {
        // The plain line merge must conflict, or the case proves nothing.
        let [b, o, t] = texts;
        assert!(!super::super::line_merge(b, o, t, &Default::default()).is_clean());
        merge(texts, &line::MergeOptions::default(), lang, false)
    }

    #[test]
    fn whitespace_only_side_yields_to_the_other_side() {
        for lang in [Language::JavaScript, Language::TypeScript, Language::Tsx] {
            assert_eq!(run([BASE, OURS, THEIRS], lang).as_deref(), Some(OURS));
            assert_eq!(run([BASE, THEIRS, OURS], lang).as_deref(), Some(OURS));
        }
    }

    #[test]
    fn layout_only_hunks() {
        let only = |b: &str, s: &str| {
            let hunks = line::diff_hunks(b, s, Default::default());
            let (b, s) = (lines(b, false), lines(s, false));
            assert!(!hunks.is_empty());
            hunks.iter().all(|h| layout_only(&b, &s, h, is_comment))
        };
        let cases: &[(&str, &str, &str, bool)] = &[
            ("blank removed", "a();\n\nb();\n", "a();\nb();\n", true),
            ("blank added", "a();\nb();\n", "a();\n\nb();\n", true),
            ("blank removed at line 0", "\na();\n", "a();\n", true),
            (
                "re-indented, blank removed",
                "a();\n\nb();\n",
                "  a();\n  b();\n",
                true,
            ),
            ("token changed", "a();\n\nb();\n", "a();\nc();\n", false),
            ("lines joined", "a();\nb();\n", "a(); b();\n", false),
            (
                "blank after a line comment",
                "// x\n\nb();\n",
                "// x\nb();\n",
                false,
            ),
            (
                "blank after a block comment",
                "/*\n x\n*/\n\nb();\n",
                "/*\n x\n*/\nb();\n",
                false,
            ),
            (
                "one of two blanks after a comment",
                "// x\n\n\nb();\n",
                "// x\n\nb();\n",
                false,
            ),
            (
                "re-indented comment and blank",
                "// x\n\nb();\n",
                "  // x\n  \n  b();\n",
                true,
            ),
            ("final newline", "a();\nb();\n", "a();\n  b();", false),
            ("line endings", "a();\nb();\n", "a();\r\nb();\n", false),
            (
                "blank in a template literal",
                "x = `a\n\nb`;\n",
                "x = `a\nb`;\n",
                false,
            ),
            (
                "unkeyed line",
                "a();\nx = b / c;\n",
                "a();\n  x = b / c;\n",
                false,
            ),
        ];
        for (name, b, s, want) in cases {
            assert_eq!(only(b, s), *want, "{name}");
            assert_eq!(only(s, b), *want, "{name}, reversed");
        }
    }

    /// Bead yonk-8v4xz: in Python only blank lines outside strings are layout.
    #[test]
    fn python_layout_only_hunks() {
        let only = |b: &str, s: &str| {
            let hunks = line::diff_hunks(b, s, Default::default());
            let (b, s) = (python::lines(b).unwrap(), python::lines(s).unwrap());
            assert!(!hunks.is_empty());
            hunks
                .iter()
                .all(|h| layout_only(&b, &s, h, |l| l.starts_with('#')))
        };
        let cases: &[(&str, &str, &str, bool)] = &[
            ("blank removed", "a()\n\nb()\n", "a()\nb()\n", true),
            ("blank of spaces", "a()\n  \nb()\n", "a()\nb()\n", true),
            ("in brackets", "f(\n\n  a)\n", "f(\n  a)\n", true),
            (
                "after a docstring",
                "'''x\n'''\n\na()\n",
                "'''x\n'''\na()\n",
                true,
            ),
            ("re-indented", "a()\nb()\n", "a()\n  b()\n", false),
            (
                "re-indented, blank removed",
                "a()\n\nb()\n",
                "a()\n  b()\n",
                false,
            ),
            ("re-spaced", "f(a,b)\n", "f(a, b)\n", false),
            ("trailing space", "a()\n", "a() \n", false),
            ("token changed", "a()\n\nb()\n", "a()\nc()\n", false),
            ("after a comment", "# x\n\nb()\n", "# x\nb()\n", false),
            (
                "in a string",
                "x = '''a\n\nb'''\n",
                "x = '''a\nb'''\n",
                false,
            ),
            (
                "after a backslash",
                "x = 1 \\\n\ny()\n",
                "x = 1 \\\ny()\n",
                false,
            ),
            ("line endings", "a()\n\nb()\n", "a()\n\r\nb()\n", false),
        ];
        for (name, b, s, want) in cases {
            assert_eq!(only(b, s), *want, "{name}");
            assert_eq!(only(s, b), *want, "{name}, reversed");
        }
    }

    /// Conflicts [`merge`] must leave alone in Python, whatever the mergers
    /// after it do with them.
    #[test]
    fn python_layout_that_does_not_yield() {
        let cases = [
            (
                "blank next to the edit",
                "def f():\n    a(1)\n\n    b(1)\n",
                "def f():\n    a(1)\n    b(1)\n",
                "def f():\n    a(2)\n\n    b(1)\n",
            ),
            (
                "blank after a backslash",
                "def f():\n    x = 1 \\\n\n    b(1)\n    c()\n",
                "def f():\n    x = 1 \\\n    b(1)\n    c()\n",
                "def f():\n    y()\n    c()\n",
            ),
            (
                "a string the lexer is not sure of",
                "def f():\n    a(f\"{d[\"k\"]}\")\n\n    b(1)\n    c()\n",
                "def f():\n    a(f\"{d[\"k\"]}\")\n    b(1)\n    c()\n",
                "def f():\n    y()\n    c()\n",
            ),
        ];
        for (name, b, o, t) in cases {
            assert_eq!(run([b, o, t], Language::Python), None, "{name}");
            assert_eq!(run([b, t, o], Language::Python), None, "{name}, swapped");
        }
    }

    /// Bead yonk-ccmsd.10: only a blank line inside the other side's region
    /// gives way, not one next to its edit.
    #[test]
    fn blank_line_next_to_an_edit_does_not_yield() {
        let b = "function f() {\n  a(1);\n\n  b(1);\n}\n";
        let o = "function f() {\n  a(1);\n  b(1);\n}\n";
        let t = "function f() {\n  a(2);\n\n  b(1);\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        assert_eq!(run([b, t, o], Language::JavaScript), None);
    }

    #[test]
    fn go_whitespace_only_side_yields() {
        let b = "func f() int {\n\tx := g(1,2)\n\treturn x\n}\n";
        let o = "func f() int {\n\tx := g(1, 2)  \n\treturn x\n}\n";
        let t = "func f() int {\n\tx := g(1, 3)\n\treturn x\n}\n";
        assert_eq!(run([b, o, t], Language::Go).as_deref(), Some(t));
        assert_eq!(run([b, t, o], Language::Go).as_deref(), Some(t));
    }

    #[test]
    fn whitespace_only_change_away_from_the_other_side_is_kept() {
        // Theirs re-spaces line 2 (next to ours' edit) and line 6 (far
        // from it): only line 2 yields.
        let b = "function f() {\n  a(1);\n  b(1);\n  c();\n  d();\n  e(1);\n}\n";
        let o = "function f() {\n  a(1);\n  b(2);\n  c();\n  d();\n  e(1);\n}\n";
        let t = "function f() {\n  a( 1 );\n  b(1);\n  c();\n  d();\n  e( 1 );\n}\n";
        let want = "function f() {\n  a(1);\n  b(2);\n  c();\n  d();\n  e( 1 );\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript).as_deref(), Some(want));
    }

    #[test]
    fn same_change_spaced_differently_takes_ours() {
        let b = "function f() {\n  a(1);\n}\n";
        let o = "function f() {\n  a(2, 3);\n}\n";
        let t = "function f() {\n  a(2,3);\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript).as_deref(), Some(o));
        // Both sides re-spaced the line differently.
        let o = "function f() {\n  a( 1 );\n}\n";
        let t = "function f() {\n    a(1);\n}\n";
        assert_eq!(run([b, o, t], Language::TypeScript).as_deref(), Some(o));
    }

    /// Bead yonk-bm7z (express db4448d, `examples/cookies/app.js`): theirs
    /// joins an `if` and its body onto one line, ours edits the body. The
    /// join is layout, so ours' edit merges, and since bead yonk-nvpg it
    /// lands in theirs' joined line, as in the human merge.
    #[test]
    fn joined_or_split_lines_yield_to_the_other_side() {
        let base = "function f(app) {\n  if ('test' != env)\n    app.use(express.logger(':m'));\n  done();\n}\n";
        let ours =
            "function f(app) {\n  if ('test' != env)\n    app.use(logger(':m'));\n  done();\n}\n";
        let theirs = "function f(app) {\n  if ('test' != env) app.use(express.logger(':m'));\n  done();\n}\n";
        let human =
            "function f(app) {\n  if ('test' != env) app.use(logger(':m'));\n  done();\n}\n";
        for lang in [Language::JavaScript, Language::TypeScript] {
            assert_eq!(run([base, ours, theirs], lang).as_deref(), Some(human));
            assert_eq!(run([base, theirs, ours], lang).as_deref(), Some(human));
        }
        // A call's arguments split over lines, against an edit next to it.
        let base = "function g() {\n  call(a, b, c);\n  x = 1;\n}\n";
        let ours = "function g() {\n  call(a,\n       b, c);\n  x = 1;\n}\n";
        let theirs = "function g() {\n  call(a, b, c);\n  x = 2;\n}\n";
        assert_eq!(
            run([base, ours, theirs], Language::JavaScript).as_deref(),
            Some(theirs)
        );
        // Go: a break after `,` is layout.
        let base = "func g() {\n\tcall(a, b)\n\tx = 1\n}\n";
        let ours = "func g() {\n\tcall(a,\n\t\tb)\n\tx = 1\n}\n";
        let theirs = "func g() {\n\tcall(a, b)\n\tx = 2\n}\n";
        assert_eq!(
            run([base, ours, theirs], Language::Go).as_deref(),
            Some(theirs)
        );
    }

    /// Bead yonk-nvpg: the joining side keeps its one line when the other
    /// side edited inside the joined lines; otherwise base's layout comes
    /// back with the edit (bead yonk-bm7z's behaviour).
    #[test]
    fn joining_side_keeps_its_layout_when_the_edit_is_inside() {
        let cases: &[(&str, &str, &str, &str, &str, Language)] = &[
            (
                "JS call arguments joined, one argument edited",
                "function g() {\n  call(a,\n       b);\n  x = 1;\n}\n",
                "function g() {\n  call(a,\n       c);\n  x = 1;\n}\n",
                "function g() {\n  call(a, b);\n  x = 1;\n}\n",
                "function g() {\n  call(a, c);\n  x = 1;\n}\n",
                Language::JavaScript,
            ),
            (
                "JS operator continuation joined, both lines edited",
                "function g() {\n  p = q +\n    f(1);\n  x();\n}\n",
                "function g() {\n  p = r +\n    h(2);\n  x();\n}\n",
                "function g() {\n  p = q + f(1);\n  x();\n}\n",
                "function g() {\n  p = r + h(2);\n  x();\n}\n",
                Language::JavaScript,
            ),
            (
                "Go arguments joined, one edited",
                "func g() {\n\tcall(a,\n\t\tb)\n\tx = 1\n}\n",
                "func g() {\n\tcall(a,\n\t\tc)\n\tx = 1\n}\n",
                "func g() {\n\tcall(a, b)\n\tx = 1\n}\n",
                "func g() {\n\tcall(a, c)\n\tx = 1\n}\n",
                Language::Go,
            ),
            (
                "CRLF line endings are kept",
                "function g() {\r\n  if (a)\r\n    b();\r\n  x();\r\n}\r\n",
                "function g() {\r\n  if (a)\r\n    c();\r\n  x();\r\n}\r\n",
                "function g() {\r\n  if (a) b();\r\n  x();\r\n}\r\n",
                "function g() {\r\n  if (a) c();\r\n  x();\r\n}\r\n",
                Language::JavaScript,
            ),
            (
                "bead yonk-amj1: a method chain joined, the call edited",
                "function g() {\n  p = q\n    .then(f);\n  x();\n}\n",
                "function g() {\n  p = q\n    .then(h);\n  x();\n}\n",
                "function g() {\n  p = q.then(f);\n  x();\n}\n",
                "function g() {\n  p = q.then(h);\n  x();\n}\n",
                Language::JavaScript,
            ),
            (
                "bead yonk-amj1: a longer chain joined, the receiver edited",
                "function g() {\n  p = q\n    .then(f)\n    .catch(e);\n  x();\n}\n",
                "function g() {\n  p = r\n    .then(f)\n    .catch(e);\n  x();\n}\n",
                "function g() {\n  p = q.then(f).catch(e);\n  x();\n}\n",
                "function g() {\n  p = r.then(f).catch(e);\n  x();\n}\n",
                Language::TypeScript,
            ),
            (
                "Go: a chain broken after the `.` joined, the call edited",
                "func g() {\n\tp := q.\n\t\tThen(f)\n\tx()\n}\n",
                "func g() {\n\tp := q.\n\t\tThen(h)\n\tx()\n}\n",
                "func g() {\n\tp := q.Then(f)\n\tx()\n}\n",
                "func g() {\n\tp := q.Then(h)\n\tx()\n}\n",
                Language::Go,
            ),
            (
                "bead yonk-amj1: a chain joined, an edit next to it",
                "function g() {\n  p = q\n    .then(f);\n  x(1);\n}\n",
                "function g() {\n  p = q\n    .then(f);\n  x(2);\n}\n",
                "function g() {\n  p = q.then(f);\n  x(1);\n}\n",
                "function g() {\n  p = q\n    .then(f);\n  x(2);\n}\n",
                Language::JavaScript,
            ),
            (
                "an added statement can't join: base layout, with the edit",
                "function g() {\n  if (a) {\n    b();\n  }\n  x();\n}\n",
                "function g() {\n  if (a) {\n    b();\n    c();\n  }\n  x();\n}\n",
                "function g() {\n  if (a) { b(); }\n  x();\n}\n",
                "function g() {\n  if (a) {\n    b();\n    c();\n  }\n  x();\n}\n",
                Language::JavaScript,
            ),
            (
                "the edit is next to the joined lines: base layout, with the edit",
                "function g() {\n  call(a,\n       b);\n  x = 1;\n}\n",
                "function g() {\n  call(a,\n       b);\n  x = 2;\n}\n",
                "function g() {\n  call(a, b);\n  x = 1;\n}\n",
                "function g() {\n  call(a,\n       b);\n  x = 2;\n}\n",
                Language::JavaScript,
            ),
        ];
        for (name, b, o, t, want, lang) in cases {
            assert_eq!(run([b, o, t], *lang).as_deref(), Some(*want), "{name}");
            assert_eq!(
                run([b, t, o], *lang).as_deref(),
                Some(*want),
                "{name} (sides swapped)"
            );
        }
    }

    #[test]
    fn rejoin_needs_the_same_tokens() {
        // `1` and `.toString()` joined tightly would be `1.toString()`, a
        // different token: no join.
        let other = lines("  x = 1\n    .toString();\n", false);
        let joiner = lines("  x = 1 .toString();\n", false);
        let hunks = [(0..1, 0..1)];
        assert_eq!(rejoin(&(0..2), &joiner[0], &other, &hunks, false), None);
        // Overlapping replacements are refused.
        let side = lines("a\nb\nc\n", false);
        assert_eq!(
            splice(&side, vec![(0..2, "x\n".into()), (1..3, "y\n".into())]),
            None
        );
        assert_eq!(
            splice(&side, vec![(1..3, "y\n".into()), (0..1, "x\n".into())]).as_deref(),
            Some("x\ny\n")
        );
    }

    /// A join or split that may move where a statement ends is a real
    /// change: it stays a conflict.
    #[test]
    fn joins_that_may_change_statement_ends_still_conflict() {
        let cases: &[(&str, &str, &str, &str, Language)] = &[
            (
                "return before a break (JS returns undefined)",
                "function f() {\n  a();\n  return\n    x;\n}\n",
                "function f() {\n  b();\n  return\n    x;\n}\n",
                "function f() {\n  a();\n  return x;\n}\n",
                Language::JavaScript,
            ),
            (
                "++ after a break",
                "function f() {\n  a = b\n  ++c;\n  d();\n}\n",
                "function f() {\n  a = b\n  ++c;\n  e();\n}\n",
                "function f() {\n  a = b ++c;\n  d();\n}\n",
                Language::JavaScript,
            ),
            (
                "a break after type arguments (joined, it is a comparison)",
                "function f() {\n  x = a<b>\n  c();\n  d();\n}\n",
                "function f() {\n  x = a<b>\n  c();\n  e();\n}\n",
                "function f() {\n  x = a<b> c();\n  d();\n}\n",
                Language::TypeScript,
            ),
            (
                "a statement after an if body on its line",
                "function f() {\n  if (a) g()\n  h();\n  d();\n}\n",
                "function f() {\n  if (a) g()\n  h();\n  e();\n}\n",
                "function f() {\n  if (a) g() h();\n  d();\n}\n",
                Language::JavaScript,
            ),
            (
                "a line comment before the break",
                "function f() {\n  g(a, // why\n    b);\n  d();\n}\n",
                "function f() {\n  g(a, // why\n    b);\n  e();\n}\n",
                "function f() {\n  g(a, // why b);\n  d();\n}\n",
                Language::JavaScript,
            ),
            (
                "a number joined to a `.` makes a different token",
                "function f() {\n  x = 1\n    .toFixed(2);\n  d();\n}\n",
                "function f() {\n  x = 1\n    .toFixed(2);\n  e();\n}\n",
                "function f() {\n  x = 1.toFixed(2);\n  d();\n}\n",
                Language::JavaScript,
            ),
            (
                "Go inserts a semicolon before a leading `.`",
                "func f() {\n\tx := q\n\t\t.Then(f)\n\td()\n}\n",
                "func f() {\n\tx := q\n\t\t.Then(f)\n\te()\n}\n",
                "func f() {\n\tx := q.Then(f)\n\td()\n}\n",
                Language::Go,
            ),
            (
                "Go inserts a semicolon after an identifier",
                "func f() {\n\tx := a\n\ty()\n\td()\n}\n",
                "func f() {\n\tx := a\n\ty()\n\te()\n}\n",
                "func f() {\n\tx := a y()\n\td()\n}\n",
                Language::Go,
            ),
            (
                "Go return before a break",
                "func f() int {\n\treturn\n\t\tx\n\td()\n}\n",
                "func f() int {\n\treturn\n\t\tx\n\te()\n}\n",
                "func f() int {\n\treturn x\n\td()\n}\n",
                Language::Go,
            ),
        ];
        for (name, b, o, t, lang) in cases {
            assert_eq!(run([b, o, t], *lang), None, "{name}");
            assert_eq!(run([b, t, o], *lang), None, "{name} (sides swapped)");
        }
    }

    #[test]
    fn break_is_layout_rules() {
        let js = |p: &str, n: &str| break_is_layout(p, n, false);
        assert!(js("f(a,", "b)"));
        assert!(js("x=a", ".b()"));
        assert!(js("if(a)", "g();"));
        assert!(js("while(f(a))", "g();"));
        assert!(js("else", "g();"));
        assert!(!js("return", "x;"));
        assert!(!js("throw", "e;"));
        assert!(!js("x=a", "++b;"));
        assert!(!js("a++", "b;"));
        assert!(!js("x=a", "!b;"));
        assert!(!js("x=a", "y=b;"));
        assert!(!js("if(a)g()", "h();"));
        assert!(js("if(s==')')", "g();"));
        // A `>` may close type arguments, and a `<` may open type parameters.
        assert!(!js("x=a<b>", "c();"));
        assert!(!js("x=a<b>", "-1;"));
        assert!(!js("x:A<B<c>>", "[k]:d"));
        assert!(!js("a:Foo", "<T>(x):void"));
        assert!(js("f=()=>", "g()"));
        assert!(js("x:Array<", "string>"));
        assert!(!js("if(a)(b)", "c;"));
        let go = |p: &str, n: &str| break_is_layout(p, n, true);
        assert!(go("f(a,", "b)"));
        assert!(go("if a&&", "b {"));
        assert!(!go("x:=a", ".b()"));
        assert!(!go("return", "x"));
        assert!(!go("f()", "g()"));
    }

    #[test]
    fn never_merges_python() {
        let b = "def f():\n    x = g(1,2)\n    return x\n";
        let o = "def f():\n    x = g(1, 2)\n    return x\n";
        let t = "def f():\n    x = g(1, 3)\n    return x\n";
        assert_eq!(run([b, o, t], Language::Python), None);
        // Re-indenting a Python line moves it into or out of a block.
        let b = "def f():\n    if a:\n        x()\n    y()\n";
        let o = "def f():\n    if a:\n        x()\n        y()\n";
        let t = "def f():\n    if a:\n        x(1)\n    y()\n";
        assert_eq!(run([b, o, t], Language::Python), None);
    }

    #[test]
    fn real_conflicts_and_content_whitespace_still_conflict() {
        let b = "function f() {\n  a('x y');\n}\n";
        // Theirs changes a string's spaces: content, not layout.
        let o = "function f() {\n  a('x y', 2);\n}\n";
        let t = "function f() {\n  a('x  y');\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        // Template literal.
        let b = "function f() {\n  a(`x y`);\n}\n";
        let o = "function f() {\n  a(`x y`, 2);\n}\n";
        let t = "function f() {\n  a(`x  y`);\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        // Both sides really changed the line.
        let b = "function f() {\n  a(1);\n}\n";
        let o = "function f() {\n  a(2);\n}\n";
        let t = "function f() {\n  a( 3 );\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        // `+ +b` to `++b` is not whitespace-only.
        let b = "function f() {\n  x = a + +b;\n}\n";
        let o = "function f() {\n  x = a + +c;\n}\n";
        let t = "function f() {\n  x = a ++b;\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        // A Go build directive is not a comment to re-space.
        let b = "//go:build linux\nfunc f() {\n\ta(1)\n}\n";
        let o = "// go:build linux\nfunc f() {\n\ta(1)\n}\n";
        let t = "//go:build darwin\nfunc f() {\n\ta(1)\n}\n";
        assert_eq!(run([b, o, t], Language::Go), None);
    }

    #[test]
    fn may_hold_jsx_tells_generics_from_jsx_in_typescript() {
        let ts = Language::TypeScript;
        for text in [
            "",
            "Array<string>",
            "Map<string, Array<number>>",
            "<T>(x: T) => x",
            "<Foo>x",
            "a < b",
            "a <",
            "a /",
        ] {
            assert!(!may_hold_jsx(text, ts), "{text:?}");
        }
        for text in [
            "<p>a</p>",
            "<></>",
            "<a/>",
            "<a / >",
            "<p>a< / p>",
            "<p>a<\n/p>",
            "<p>é</p>é",
        ] {
            assert!(may_hold_jsx(text, ts), "{text:?}");
        }
        for lang in [Language::Tsx, Language::JavaScript] {
            assert!(may_hold_jsx("Array<string>", lang), "{lang:?}");
        }
    }

    #[test]
    fn jsx_is_left_alone() {
        let b = "function A() {\n  return <p>a b</p>;\n}\n";
        let o = "function A() {\n  return <p>a  b</p>;\n}\n";
        let t = "function A() {\n  return <p>a c</p>;\n}\n";
        assert_eq!(run([b, o, t], Language::Tsx), None);
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        assert_eq!(run([b, o, t], Language::TypeScript), None);
        let b = "function A() {\n  return (\n    <p>\n      a b\n    </p>\n  );\n}\n";
        let o = "function A() {\n  return (\n    <p>\n      a  b\n    </p>\n  );\n}\n";
        let t = "function A() {\n  return (\n    <p>\n      a c\n    </p>\n  );\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        assert_eq!(run([b, o, t], Language::TypeScript), None);
    }

    /// Bead yonk-o9vv (Chart.js 924a5d0, `src/core/core.legend.js`): base
    /// has a line of tabs, then an empty line. Ours deletes the empty line,
    /// theirs the tab line, and the diff puts the two deletions next to
    /// each other. Theirs' deletion slides onto ours', so both delete the
    /// same line and ours' layout stays (in both directions).
    #[test]
    fn adjacent_deletions_of_equal_blank_lines_merge() {
        let b = "function f() {\n\t\tif (a) {\n\t\t\tb();\n\t\t}\n\t\t\n\n\t\tdraw();\n}\n";
        let o = "function f() {\n\t\tif (a) {\n\t\t\tb();\n\t\t}\n\t\t\n\t\tdraw();\n}\n";
        let t = "function f() {\n\t\tif (a) {\n\t\t\tb();\n\t\t}\n\n\t\tdraw();\n}\n";
        for lang in [Language::JavaScript, Language::TypeScript, Language::Go] {
            assert_eq!(run([b, o, t], lang).as_deref(), Some(o));
            assert_eq!(run([b, t, o], lang).as_deref(), Some(t));
        }
        // With a real edit of ours elsewhere and a whitespace-only change of
        // theirs away from it (as in the Chart.js file), both are kept.
        let o2 = o.replace("b();", "b(1);");
        let t2 = t.replace("draw();\n}", "draw();\n\t\t\n}");
        let want = o2.replace("draw();\n}", "draw();\n\t\t\n}");
        let got = run([b, &o2, &t2], Language::JavaScript);
        assert_eq!(got.as_deref(), Some(want.as_str()));
    }

    /// A deletion next to the other side's edit slides away from it when
    /// the lines it passes over key the same, and the edit merges.
    #[test]
    fn deletion_slides_away_from_an_edit() {
        let b = "function f() {\n  a();\n  x( 1 );\n  x(1);\n  b();\n}\n";
        // Theirs deletes the second `x(1)`; the diff deletes `x( 1 );`.
        let t = "function f() {\n  a();\n  x(1);\n  b();\n}\n";
        let o = "function f() {\n  a(2);\n  x( 1 );\n  x(1);\n  b();\n}\n";
        let want = "function f() {\n  a(2);\n  x( 1 );\n  b();\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript).as_deref(), Some(want));
    }

    /// The slide never moves a deletion over lines that differ in more than
    /// layout: a string's spaces, a template literal, a different token, or
    /// any Python line.
    #[test]
    fn deletions_do_not_slide_over_different_lines() {
        let cases = [
            ("  x(1);\n", "  x(2);\n"),
            ("  x('a b');\n", "  x('a  b');\n"),
            ("  x(`a b`);\n", "  x(`a  b`);\n"),
        ];
        for (first, second) in cases {
            let b = format!("function f() {{\n  a();\n{first}{second}  b();\n}}\n");
            let o = format!("function f() {{\n  a(2);\n{first}{second}  b();\n}}\n");
            // Theirs deletes `first`, next to ours' edit.
            let t = format!("function f() {{\n  a();\n{second}  b();\n}}\n");
            assert_eq!(run([&b, &o, &t], Language::JavaScript), None, "{first}");
        }
        let b = "def f():\n    a()\n    x(1)\n    x( 1 )\n    b()\n";
        let o = "def f():\n    a(2)\n    x(1)\n    x( 1 )\n    b()\n";
        let t = "def f():\n    a()\n    x( 1 )\n    b()\n";
        assert_eq!(run([b, o, t], Language::Python), None);
    }

    /// Bead yonk-n4eh: a deletion never slides over a base line the other
    /// side changed or inserted inside.
    #[test]
    fn deletions_do_not_slide_over_changed_lines() {
        // Equal keys, different bytes, so a slide really rewrites theirs.
        let x = ["  x(1);\n", "  x( 1 );\n", "  x(  1 );\n", "  x(   1 );\n"];
        let wrap = |body: &str| format!("function f() {{\n  a();\n{body}  b();\n}}\n");
        // (lines, deleted by theirs, changed by ours, ours inserts after it
        // instead of editing): before the fix each merged cleanly.
        let cases = [
            (3, 2, 1, true),
            (4, 0, 1, false),
            (4, 3, 2, false),
            (4, 3, 2, true),
        ];
        for (n, (k, d, e, ins)) in cases.into_iter().enumerate() {
            let b = wrap(&x[..k].concat());
            let t = wrap(&(0..k).filter(|j| *j != d).map(|j| x[j]).collect::<String>());
            let o = (0..k)
                .map(|j| match (j == e, ins) {
                    (false, _) => x[j].to_string(),
                    (true, true) => format!("{}  y();\n", x[j]),
                    (true, false) => "  x(2);\n".to_string(),
                })
                .collect::<String>();
            let o = wrap(&o);
            assert_eq!(run([&b, &o, &t], Language::JavaScript), None, "case {n}");
            assert_eq!(run([&b, &t, &o], Language::JavaScript), None, "case {n}");
        }
    }

    /// Bead yonk-d0ai: theirs inserts an empty line before a tab-only
    /// line, right after ours' edit. Inserting it after the tab line means
    /// the same, touches nothing, and merges; theirs' inserted line is kept
    /// as written (in both directions).
    #[test]
    fn insertion_slides_down_away_from_an_edit() {
        let b = "function f() {\n\t\tif (a) {\n\t\t\tb();\n\t\t}\n\t\t\n\t\tdraw();\n}\n";
        let o = "function f() {\n\t\tif (a) {\n\t\t\tb();\n\t\t} // done\n\t\t\n\t\tdraw();\n}\n";
        let t = "function f() {\n\t\tif (a) {\n\t\t\tb();\n\t\t}\n\n\t\t\n\t\tdraw();\n}\n";
        let want =
            "function f() {\n\t\tif (a) {\n\t\t\tb();\n\t\t} // done\n\t\t\n\n\t\tdraw();\n}\n";
        for lang in [Language::JavaScript, Language::TypeScript, Language::Go] {
            assert_eq!(run([b, o, t], lang).as_deref(), Some(want), "{lang:?}");
            assert_eq!(run([b, t, o], lang).as_deref(), Some(want), "{lang:?}");
        }
        // A keyed code line: `x( 1 );` inserted before `x(1);` is `x(1);`
        // inserted after it.
        let b = "function f() {\n  a();\n  x(1);\n  b();\n}\n";
        let o = "function f() {\n  a(2);\n  x(1);\n  b();\n}\n";
        let t = "function f() {\n  a();\n  x( 1 );\n  x(1);\n  b();\n}\n";
        let want = "function f() {\n  a(2);\n  x(1);\n  x( 1 );\n  b();\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript).as_deref(), Some(want));
    }

    /// The insertion slides up when the other side's edit is below it, and
    /// a multi-line insertion rotates: theirs inserts `\n  x();\n` after a
    /// blank line, ours edits the next line.
    #[test]
    fn insertion_slides_up_away_from_an_edit() {
        let b = "function f() {\n  a();\n  \n  b();\n}\n";
        let o = "function f() {\n  a();\n  \n  b(2);\n}\n";
        let t = "function f() {\n  a();\n  \n\n  b();\n}\n";
        let want = "function f() {\n  a();\n\n  \n  b(2);\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript).as_deref(), Some(want));
        assert_eq!(run([b, t, o], Language::JavaScript).as_deref(), Some(want));
        // Two inserted lines, `x( );` then an empty line, after `  x();`
        // and a blank line: sliding up by one rotates them to an empty line
        // then `x( );`, inserted after `  x();`.
        let b = "function f() {\n  a();\n  x();\n  \n  b();\n}\n";
        let o = "function f() {\n  a();\n  x();\n  \n  b(2);\n}\n";
        let t = "function f() {\n  a();\n  x();\n  \n  x( );\n\n  b();\n}\n";
        let got = run([b, o, t], Language::JavaScript);
        let want = "function f() {\n  a();\n  x();\n\n  x( );\n  \n  b(2);\n}\n";
        assert_eq!(got.as_deref(), Some(want));
    }

    /// Never a slide over a line the other side changed, or over unkeyed or
    /// different lines, or in Python: which of two equal lines the other
    /// side edited is unknowable, so those stay conflicts.
    #[test]
    fn insertions_do_not_slide_over_changed_or_different_lines() {
        // Theirs inserts `x( 1 );` before two `x(1);`; ours edits the first
        // of them. Sliding down by two would pass ours' edit.
        let b = "function f() {\n  a();\n  x(1);\n  x(1);\n  b();\n}\n";
        let o = "function f() {\n  a();\n  x(2);\n  x(1);\n  b();\n}\n";
        let t = "function f() {\n  a();\n  x( 1 );\n  x(1);\n  x(1);\n  b();\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        assert_eq!(run([b, t, o], Language::JavaScript), None);
        // Ours inserts at the same point: still a conflict.
        let o = "function f() {\n  a();\n  y();\n  x(1);\n  x(1);\n  b();\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
        let cases = [
            ("  x(2);\n", "  x(1);\n"),
            ("  x('a  b');\n", "  x('a b');\n"),
            ("  x(`a  b`);\n", "  x(`a b`);\n"),
        ];
        for (ins, next) in cases {
            let b = format!("function f() {{\n  a();\n{next}  b();\n}}\n");
            let o = format!("function f() {{\n  a(2);\n{next}  b();\n}}\n");
            let t = format!("function f() {{\n  a();\n{ins}{next}  b();\n}}\n");
            assert_eq!(run([&b, &o, &t], Language::JavaScript), None, "{ins}");
        }
        let b = "def f():\n    a()\n    x(1)\n    b()\n";
        let o = "def f():\n    a(2)\n    x(1)\n    b()\n";
        let t = "def f():\n    a()\n    x( 1 )\n    x(1)\n    b()\n";
        assert_eq!(run([b, o, t], Language::Python), None);
    }

    /// Both sides delete one of two equal lines next to each other, and one
    /// side also edits the line next to them: still a conflict where the
    /// edit really clashes.
    #[test]
    fn slid_deletion_still_conflicts_with_a_real_clash() {
        let b = "function f() {\n  a();\n\n\n  b();\n}\n";
        let o = "function f() {\n  a(1);\n\n  b();\n}\n";
        let t = "function f() {\n  a(2);\n\n  b();\n}\n";
        assert_eq!(run([b, o, t], Language::JavaScript), None);
    }

    /// Bead yonk-8pj0, reduced from Chart.js 148c66f `core.title.js`: ours
    /// turns a blank line into `var me = this;` plus a line of spaces (one
    /// hunk, half real, half layout) and rewrites the call; theirs edits the
    /// comment line between them.
    const UPDATE_BASE: &str = "function update(w) {\n\n  // Update Lifecycle - long\n  this.beforeUpdate();\n  this.w = w;\n}\n";
    const UPDATE_OURS: &str = "function update(w) {\n  var me = this;\n  \n  // Update Lifecycle - long\n  me.beforeUpdate();\n  me.w = w;\n}\n";
    const UPDATE_THEIRS: &str =
        "function update(w) {\n\n  // Update Lifecycle\n  this.beforeUpdate();\n  this.w = w;\n}\n";

    /// [`undo_touching`] then the statement merge, as `unit_merge` runs them.
    fn composed(texts: [&str; 3], lang: Language) -> Option<String> {
        let opts = line::MergeOptions::default();
        let [o, t] = undo_touching(texts, &opts, lang, false)?;
        super::super::statements::merge([texts[0], &o, &t], lang, &opts)
    }

    #[test]
    fn mixed_hunk_layout_is_undone_for_the_statement_merge() {
        let js = Language::JavaScript;
        let opts = line::MergeOptions::default();
        let texts = [UPDATE_BASE, UPDATE_OURS, UPDATE_THEIRS];
        // Neither merge alone takes it: the hunk is not whitespace-only,
        // and the statement merge sees it touch theirs' comment edit.
        assert_eq!(run(texts, js), None);
        assert_eq!(super::super::statements::merge(texts, js, &opts), None);
        // Ours' space line gets base's blank line back; theirs is as is.
        let undone = UPDATE_OURS.replace("\n  \n", "\n\n");
        assert_eq!(
            undo_touching(texts, &opts, js, false),
            Some([undone, UPDATE_THEIRS.to_owned()])
        );
        let want = "function update(w) {\n  var me = this;\n\n  // Update Lifecycle\n  me.beforeUpdate();\n  me.w = w;\n}\n";
        assert_eq!(composed(texts, js).as_deref(), Some(want));
        let swapped = [UPDATE_BASE, UPDATE_THEIRS, UPDATE_OURS];
        assert_eq!(composed(swapped, js).as_deref(), Some(want));
    }

    /// Only layout changes that touch the other side's changes are undone,
    /// line endings and a final newline never change, and nothing is
    /// adjusted where whitespace may be syntax or content.
    #[test]
    fn undo_touching_limits() {
        let js = Language::JavaScript;
        let opts = line::MergeOptions::default();
        // A re-spaced line away from theirs' change is kept.
        let far = format!("{}x( 1 );\n", UPDATE_OURS);
        let base = format!("{UPDATE_BASE}x(1);\n");
        let theirs = format!("{UPDATE_THEIRS}x(1);\n");
        let [o, _] = undo_touching([&base, &far, &theirs], &opts, js, false).unwrap();
        assert!(o.ends_with("}\nx( 1 );\n") && o.contains("\n\n  // Update"));
        // No layout change touches the other side: nothing to do.
        let o = UPDATE_OURS.replace("\n  \n", "\n\n");
        assert_eq!(
            undo_touching([UPDATE_BASE, &o, UPDATE_THEIRS], &opts, js, false),
            None
        );
        // A CRLF line and a missing final newline are not layout here.
        let crlf = UPDATE_OURS.replace("\n  \n", "\n  \r\n");
        assert_eq!(
            undo_touching([UPDATE_BASE, &crlf, UPDATE_THEIRS], &opts, js, false),
            None
        );
        let b = "function f() {\n  a();\n}";
        let o = "function f() {\n  a(1);\n}";
        let t = "function f() {\n  a();\n} \n";
        assert_eq!(undo_touching([b, o, t], &opts, js, false), None);
        // Python, and JS that may hold JSX, are left alone.
        let py = [
            "def f():\n\n    a()\n",
            "def f():\n    x = 1\n    \n    a()\n",
            "def f():\n\n    b()\n",
        ];
        assert_eq!(undo_touching(py, &opts, Language::Python, false), None);
        let jsx = UPDATE_OURS.replace("me.w = w;", "me.w = <a/>;");
        assert_eq!(
            undo_touching([UPDATE_BASE, &jsx, UPDATE_THEIRS], &opts, js, false),
            None
        );
        // So is TS that holds JSX, but a generic is not JSX there.
        let ts = Language::TypeScript;
        assert_eq!(
            undo_touching([UPDATE_BASE, &jsx, UPDATE_THEIRS], &opts, ts, false),
            None
        );
        let generic = UPDATE_OURS.replace("me.w = w;", "me.w = g<string>(w);");
        let texts = [UPDATE_BASE, &generic, UPDATE_THEIRS];
        assert!(undo_touching(texts, &opts, ts, false).is_some());
        assert_eq!(undo_touching(texts, &opts, Language::Tsx, false), None);
    }

    /// Undoing the layout never resolves a real clash: theirs also rewrites
    /// the call ours rewrites, or the comment ours also edits.
    #[test]
    fn undone_layout_still_conflicts_on_a_real_clash() {
        let js = Language::JavaScript;
        let opts = line::MergeOptions::default();
        let call = UPDATE_THEIRS.replace("this.beforeUpdate();", "this.beforeUpdate(w);");
        assert_eq!(composed([UPDATE_BASE, UPDATE_OURS, &call], js), None);
        let ours = UPDATE_OURS.replace("- long", "- short");
        assert_eq!(composed([UPDATE_BASE, &ours, UPDATE_THEIRS], js), None);
        // An inserted line that is not layout (a statement where base had
        // a blank line) is never swapped for base's line.
        let stmt = UPDATE_OURS.replace("\n  \n", "\n  me.ready = 1;\n");
        assert_eq!(
            undo_touching([UPDATE_BASE, &stmt, UPDATE_THEIRS], &opts, js, false),
            None
        );
    }

    fn clean_candidates(
        texts: [&str; 3],
        opts: &line::MergeOptions,
        lang: Language,
    ) -> Option<(bool, Vec<String>)> {
        let go = layout_lang(texts, lang, false)?;
        let mut candidates = Vec::new();
        visit_clean(texts, opts, go, |text| {
            candidates.push(text);
            false
        });
        Some((go, candidates))
    }

    #[test]
    fn blank_scoring_keeps_first_candidates_tokens() {
        for (lang, head) in [(Language::TypeScript, "function"), (Language::Go, "func")] {
            let texts = [
                "\n  x(1);\n  \n  x(1);\n\n",
                "\n  x(1);\n\n",
                "  \n  x(1);\n\n",
            ]
            .map(|body| format!("{head} f() {{\n{body}}}\n"));
            let texts = texts.each_ref().map(String::as_str);
            let (go, candidates) =
                clean_candidates(texts, &line::MergeOptions::default(), lang).unwrap();
            let result = run(texts, lang).unwrap();
            assert_eq!(result, texts[1], "{candidates:?}");
            assert_eq!(
                content_lines(&result, go),
                content_lines(&candidates[0], go)
            );
        }
    }

    #[test]
    fn blank_scoring_keeps_inline_spacing() {
        let texts = ["x(1);\n\nx( 1 );\n\n", "\n\nx(1);\n\n", "\nx( 1 );\n  \n\n"];
        let lang = Language::TypeScript;
        let (_, candidates) =
            clean_candidates(texts, &line::MergeOptions::default(), lang).unwrap();
        // The slide reaches the four-blank target but loses the spacing.
        assert_eq!(candidates[0], texts[2]);
        assert_eq!(candidates[1], "\n\nx(1);\n\n  \n");
        assert_eq!(run(texts, lang).as_ref(), candidates.first());
    }

    /// `(base, ours, theirs)` of `f()` with a split call next to an equal
    /// one, for [`respaced_repeat_never_moves_an_insertion`].
    fn repeat_case(go: bool, ours: &str) -> [String; 3] {
        let (head, semi, x) = if go {
            ("package p\n\nfunc f() {\n", "", "\"x\"")
        } else {
            ("function f() {\n", ";", "'x'")
        };
        let body = |b: &str| {
            format!("{head}{b}}}\n")
                .replace(';', semi)
                .replace("'x'", x)
        };
        let (a, b) = match ours {
            "args" => ("    call1(\n        'x', a1);\n", "    call1('x', a1);\n"),
            _ => ("    call1(\n        a1);\n", "    call1(a1);\n"),
        };
        let last = "    call2('x', a2);\n";
        let split = "  call1(a1 );\n  call1(\n      a1);\n";
        let new = match ours {
            "renamed" => format!("{split}    call3('x', a2);\n"),
            "deleted" => split.to_owned(),
            "args" => format!("  call1('x',\n      a1);\n  call1(\n      'x', a1);\n{last}"),
            _ => format!("{split}{last}"),
        };
        [
            body(&format!("{a}{b}{last}")),
            body(&new),
            body(&format!("{a}    v = 1;\n{b}{last}")),
        ]
    }

    #[test]
    fn respaced_repeat_never_moves_an_insertion() {
        for path in ["x.ts", "x.js", "x.go"] {
            for ours in ["split", "renamed", "deleted", "args"] {
                let [b, o, t] = repeat_case(path.ends_with(".go"), ours);
                for (l, r) in [(&o, &t), (&t, &o)] {
                    let merged = crate::merge_files(
                        std::path::Path::new(path),
                        &b,
                        l,
                        r,
                        &crate::MergeOptions::default(),
                    )
                    .unwrap();
                    let crate::MergeOutcome::Clean(text) = merged else {
                        continue;
                    };
                    let calls: Vec<usize> = text.match_indices("call1").map(|(i, _)| i).collect();
                    let v = text.find("v = 1").expect("theirs' line");
                    assert!(
                        calls.len() == 2 && calls[0] < v && v < calls[1],
                        "{path} {ours}: {text}"
                    );
                }
            }
        }
    }

    #[test]
    fn undo_touching_refuses_an_ambiguous_pairing() {
        for (go, lang) in [(false, Language::TypeScript), (true, Language::Go)] {
            for ours in ["split", "renamed", "deleted", "args"] {
                let texts = repeat_case(go, ours);
                let texts = texts.each_ref().map(String::as_str);
                let got = undo_touching(texts, &line::MergeOptions::default(), lang, false);
                assert_eq!(got, None, "{ours} go={go}");
            }
        }
    }

    #[test]
    fn undo_touching_still_undoes_next_to_a_split_call() {
        let texts = [
            format!("{UPDATE_BASE}x(\n  1);\n"),
            format!("{UPDATE_OURS}x(1);\n"),
            format!("{UPDATE_THEIRS}x(\n  1);\n"),
        ];
        let texts = texts.each_ref().map(String::as_str);
        let opts = line::MergeOptions::default();
        let [o, _] = undo_touching(texts, &opts, Language::JavaScript, false).expect("adjusted");
        assert_ne!(o, texts[1]);
        assert!(o.ends_with("x(1);\n"), "{o}");
    }

    #[test]
    fn blank_conserving_clean_candidate_wins() {
        // Ours removes the call and adds three blanks. Theirs adds two.
        // The first alignment takes ours verbatim, the slide keeps both edits.
        for (lang, head) in [(Language::TypeScript, "function"), (Language::Go, "func")] {
            let inputs = [
                "  \n\n  \n  x( 1 );\n",
                "\n  \n  \n\n  \n  \n",
                "\n  \n\n\n\n  x( 1 );\n",
                "\n  \n  \n\n\n\n  \n  \n",
            ]
            .map(|body| format!("{head} f() {{\n{body}}}\n"));
            let [b, o, t, want] = inputs.each_ref().map(String::as_str);
            let (_, candidates) = clean_candidates([b, o, t], &line::MergeOptions::default(), lang)
                .expect("a clean alignment");
            assert_eq!(candidates[0], o);
            assert_eq!(
                blank_count(want),
                blank_count(o) + blank_count(t) - blank_count(b)
            );
            assert_eq!(run([b, o, t], lang).as_deref(), Some(want));
        }
        assert_eq!(blank_count("a\n\n  \n\t\r\nb\n"), 3);
    }

    /// Bead yonk-a9k0j: a side's unit for a wrapped `f` lacks the wrapper's
    /// `}`, and its opener too when that is a unit of its own (nothing above
    /// it in the file). Its indentation must not be undone.
    #[test]
    fn a_unit_moved_into_a_block_is_not_layout() {
        let base = "// f\nfunction f(x) {\n  a(x);\n\n  b(x);\n}\n";
        let dent = "  function f(x) {\n    a(x);\n\n    b(x);\n  }\n";
        let wraps = [
            format!("if (A) {{\n  // f\n{dent}"),
            format!("  // f\n{dent}"),
            // The comment says nothing about the block.
            format!("// f\n{dent}"),
        ];
        let stmt = format!("{base}setup();\n");
        let opts = line::MergeOptions::default();
        for lang in [Language::TypeScript, Language::JavaScript] {
            for wrap in &wraps {
                for texts in [[base, wrap, &stmt], [base, &stmt, wrap]] {
                    assert_eq!(run(texts, lang), None, "{texts:#?}");
                    assert_eq!(undo_touching(texts, &opts, lang, false), None, "{texts:#?}");
                }
            }
        }
    }

    #[test]
    fn tabs_for_spaces_are_still_layout() {
        let base = "  m() {\n    a(1);\n\n    b(1);\n  }\n";
        let tabs = "\tm() {\n\t\ta(1);\n\n\t\tb(1);\n\t}\n";
        let edit = base.replace("b(1)", "b(2)");
        let js = Language::JavaScript;
        for texts in [[base, tabs, &edit], [base, &edit, tabs]] {
            let got = run(texts, js).expect("clean");
            assert!(got.contains("b(2);") && !got.contains("b(1);"), "{got}");
        }
    }

    #[test]
    fn depth_counts_brackets_in_code_only() {
        // (text, Go, depth at the end of each line)
        let cases: &[(&str, bool, &[i64])] = &[
            ("if (a) {\n  f([\n  ]);\n}\n", false, &[1, 3, 1, 0]),
            ("}\n)\n{\n", false, &[-1, -2, -1]),
            (
                "f('({[', \"}\"); // {\n/* { */ x();\n/*\n{\n*/\n",
                false,
                &[0; 5],
            ),
            ("x = `{ (\n[ ${ {a: 1} } }\n`;\n", false, &[0; 3]),
            ("x = `${ f({\n  a }) }`;\n", false, &[2, 0]),
            ("x := `{ ${\n`\nf(func() {\n", true, &[0, 0, 2]),
        ];
        for &(text, go, want) in cases {
            let got: Vec<i64> = lines(text, go).iter().map(|l| l.depth).collect();
            assert_eq!(got, want, "{text:?}");
        }
    }
}
