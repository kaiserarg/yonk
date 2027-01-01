//! Span and splice primitives for editing code by entity: `yonk edit`
//! (replace, insert, delete, rename by `path::name`) and `yonk refactor`
//! build on these.
//!
//! Everything here works on a source string and byte ranges; resolving a
//! `path::name` to a range is the caller's job (the CLI's `symbol` module).
//! Nothing writes files. An edit is a list of [`Splice`]s applied with
//! [`apply`], then checked with [`verify`]: an edit that leaves the file
//! unparseable is refused, never written.
//!
//! Text the caller hands in is re-indented to where it lands
//! ([`reindent`]), so an agent can send a method flush-left and it lands
//! inside its class at the class's indentation.

use std::ops::Range;

use crate::checks::identifier_offsets;
use crate::parse::{parse_entities, ParseError};
use crate::{Entity, Language};

mod member;

pub use member::{rename_member, Member};

/// One replacement: the bytes `range` of the source become `text`.
/// An empty range inserts; an empty `text` deletes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub range: Range<usize>,
    pub text: String,
}

impl Splice {
    pub fn new(range: Range<usize>, text: impl Into<String>) -> Self {
        Splice {
            range,
            text: text.into(),
        }
    }
}

/// Why an edit was refused.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum EditError {
    /// A range is out of bounds or not on a char boundary.
    #[error("range {start}..{end} is outside the source or splits a character")]
    BadRange { start: usize, end: usize },
    /// Two splices touch the same bytes.
    #[error("edits overlap at bytes {0}..{1}")]
    Overlap(usize, usize),
    /// The edited source no longer parses.
    #[error("the edit leaves a syntax error at line {line}; nothing was written")]
    Syntax { line: usize },
    /// The edited source could not be parsed for another reason.
    #[error("the edited file could not be parsed: {0}")]
    Parse(ParseError),
    /// A rename's new name is not an identifier.
    #[error("`{0}` is not a valid identifier")]
    BadName(String),
    /// The entity holds no identifier spelled like its name.
    #[error("no identifier `{0}` in the entity's source")]
    NoDefinition(String),
    /// Whether `name`, on this 1-based line, is the member to rename can't be
    /// told.
    #[error("can't tell whether `{name}` on line {line} is the one to rename: {why}; nothing was written")]
    MemberUnclear {
        name: String,
        line: usize,
        why: &'static str,
    },
    /// A patch's old text is empty or blank.
    #[error("the old text is empty; give the lines to replace")]
    PatchEmpty,
    /// A patch's old text occurs nowhere in the entity. `near` lists the
    /// 1-based lines that hold its first line (trimmed), if any.
    #[error("{}", no_match_message(.near))]
    PatchNoMatch { near: Vec<usize> },
    /// A patch's old text occurs more than once in the entity, starting on
    /// these 1-based lines.
    #[error("{}", ambiguous_message(.lines))]
    PatchAmbiguous { lines: Vec<usize> },
    /// Re-indenting the new text would put a line left of column 0.
    #[error(
        "the new text is indented less than the old text allows here; \
         nothing was written"
    )]
    PatchDedent,
}

fn line_list(lines: &[usize]) -> String {
    const SHOWN: usize = 10;
    let mut out = lines
        .iter()
        .take(SHOWN)
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    if lines.len() > SHOWN {
        out.push_str(&format!(" and {} more", lines.len() - SHOWN));
    }
    out
}

fn no_match_message(near: &[usize]) -> String {
    if near.is_empty() {
        "the old text matches nothing in the entity (indentation and tabs are ignored); \
         nothing was written"
            .to_string()
    } else {
        format!(
            "the old text matches nothing in the entity, though its first line is on line {}; \
             check the lines after it; nothing was written",
            line_list(near)
        )
    }
}

fn ambiguous_message(lines: &[usize]) -> String {
    format!(
        "the old text matches {} places in the entity (lines {}); add a line of context \
         to make it unique; nothing was written",
        lines.len(),
        line_list(lines)
    )
}

/// Apply `splices` to `src`. They must not overlap (two insertions at the
/// same offset are kept in the given order). Returns the new source.
pub fn apply(src: &str, splices: &[Splice]) -> Result<String, EditError> {
    let mut order: Vec<&Splice> = splices.iter().collect();
    order.sort_by_key(|s| (s.range.start, s.range.end));
    let mut out =
        String::with_capacity(src.len() + splices.iter().map(|s| s.text.len()).sum::<usize>());
    let mut at = 0;
    for s in order {
        let Range { start, end } = s.range;
        if start > end
            || end > src.len()
            || !src.is_char_boundary(start)
            || !src.is_char_boundary(end)
        {
            return Err(EditError::BadRange { start, end });
        }
        if start < at {
            return Err(EditError::Overlap(start, at));
        }
        out.push_str(&src[at..start]);
        out.push_str(&s.text);
        at = end;
    }
    out.push_str(&src[at..]);
    Ok(out)
}

/// Parse `src` as `lang` and return its entities, or why it doesn't parse.
/// The check every edit passes before it is written.
pub fn verify(lang: Language, src: &str) -> Result<Vec<Entity>, EditError> {
    parse_entities(lang, src).map_err(|err| match err {
        ParseError::Syntax { offset, .. } => EditError::Syntax {
            line: line_of(src, offset),
        },
        other => EditError::Parse(other),
    })
}

/// 1-based line holding byte `offset`.
pub fn line_of(src: &str, offset: usize) -> usize {
    let offset = offset.min(src.len());
    src.as_bytes()[..offset]
        .iter()
        .filter(|&&b| b == b'\n')
        .count()
        + 1
}

/// Byte offset of the start of the line holding `at`.
pub fn line_start(src: &str, at: usize) -> usize {
    let at = at.min(src.len());
    src[..at].rfind('\n').map_or(0, |i| i + 1)
}

/// The leading whitespace of the first non-blank line at or after `at`
/// (the indentation an entity starting there sits at).
pub fn indent_of(src: &str, at: usize) -> &str {
    let mut pos = line_start(src, at);
    for line in src[pos..].split_inclusive('\n') {
        let body = line.trim_end_matches(['\n', '\r']);
        if !body.trim().is_empty() {
            let width = body.len() - body.trim_start().len();
            return &src[pos..pos + width];
        }
        pos += line.len();
    }
    ""
}

/// Re-indent `text` to `indent`: the leading whitespace of its first
/// non-blank line is swapped for `indent` on every line that starts with
/// it. A line indented less than that (a string continuation or raw string
/// at column 0) is kept byte for byte, so its contents never change. Blank
/// lines become empty, leading and trailing blank lines are dropped, and the
/// result ends with exactly one newline (`\r\n` when `text` uses it).
/// Empty or blank `text` gives `""`.
///
/// Text already at `indent` comes back unchanged (bar the final newline),
/// so `yonk show` output handed back to `yonk edit replace` round-trips.
pub fn reindent(text: &str, indent: &str) -> String {
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    let first = lines.iter().position(|l| !l.trim().is_empty());
    let last = lines.iter().rposition(|l| !l.trim().is_empty());
    let (Some(first), Some(last)) = (first, last) else {
        return String::new();
    };
    let lines = &lines[first..=last];
    let head = lines[0];
    let base = &head[..head.len() - head.trim_start().len()];
    let mut out = String::with_capacity(text.len() + lines.len() * indent.len());
    for l in lines {
        if l.trim().is_empty() {
            // Blank: dropped to empty.
        } else if let Some(rest) = l.strip_prefix(base) {
            out.push_str(indent);
            out.push_str(rest);
        } else {
            out.push_str(l);
        }
        out.push_str(nl);
    }
    out
}

/// The splice that replaces the whole lines `range` covers with `text`,
/// re-indented to the range's first line. A range that ends mid-line (the
/// header of `class A: x = 1`) gets no final newline, so the rest of the
/// line stays on it.
pub fn replace(src: &str, range: Range<usize>, text: &str) -> Splice {
    let indent = indent_of(src, range.start);
    let mut body = reindent(text, indent);
    let mid_line =
        range.end > 0 && range.end < src.len() && src.as_bytes().get(range.end - 1) != Some(&b'\n');
    if mid_line && body.ends_with('\n') {
        body.pop();
        if body.ends_with('\r') {
            body.pop();
        }
    }
    Splice::new(range, body)
}

/// The splice that inserts `text` after the entity on lines `range`, at its
/// indentation, separated from it by the same number of blank lines that
/// separate it from its neighbour (at least one).
pub fn insert_after(src: &str, range: Range<usize>, text: &str) -> Splice {
    let indent = indent_of(src, range.start);
    let gap = "\n".repeat(blank_gap(src, &range).max(1));
    let mut body = reindent(text, indent);
    if range.end > 0 && !src[..range.end].ends_with('\n') {
        body.insert(0, '\n');
    }
    Splice::new(range.end..range.end, format!("{gap}{body}"))
}

/// The splice that inserts `text` before the entity on lines `range`, at
/// its indentation, with the same blank-line gap as [`insert_after`].
pub fn insert_before(src: &str, range: Range<usize>, text: &str) -> Splice {
    let indent = indent_of(src, range.start);
    let gap = "\n".repeat(blank_gap(src, &range).max(1));
    let body = reindent(text, indent);
    let at = line_start(src, range.start);
    Splice::new(at..at, format!("{body}{gap}"))
}

/// The splice that deletes the lines `range` covers plus the blank lines
/// after them (or before them, at the end of a block), so no double gap is
/// left behind.
pub fn delete(src: &str, range: Range<usize>) -> Splice {
    let after = blank_run_after(src, range.end);
    let range = if after > 0 && !closes_block(src, range.end + after) {
        range.start..range.end + after
    } else {
        let before = blank_run_before(src, range.start);
        range.start - before..range.end
    };
    Splice::new(range, "")
}

/// Whether the line at `at` closes a block (`}`, `)`, `]`, `end`) or the
/// file ends there: deleting the last member then takes the gap before it.
fn closes_block(src: &str, at: usize) -> bool {
    let rest = src[at.min(src.len())..].trim_start();
    rest.is_empty() || rest.starts_with(['}', ')', ']'])
}

/// Blank lines separating the entity on `range` from its nearest neighbour:
/// the run after it, else the run before it.
fn blank_gap(src: &str, range: &Range<usize>) -> usize {
    let after = count_lines(&src[range.end..range.end + blank_run_after(src, range.end)]);
    if after > 0 && !closes_block(src, range.end + blank_run_after(src, range.end)) {
        return after;
    }
    let before = blank_run_before(src, range.start);
    count_lines(&src[range.start - before..range.start])
}

fn count_lines(s: &str) -> usize {
    s.bytes().filter(|&b| b == b'\n').count()
}

/// Bytes of whole blank lines starting at line start `at`.
fn blank_run_after(src: &str, at: usize) -> usize {
    let mut n = 0;
    for line in src[at.min(src.len())..].split_inclusive('\n') {
        if !line.trim().is_empty() || !line.ends_with('\n') {
            break;
        }
        n += line.len();
    }
    n
}

/// Bytes of whole blank lines ending at line start `at`.
fn blank_run_before(src: &str, at: usize) -> usize {
    let head = &src[..at.min(src.len())];
    let mut n = 0;
    for line in head.split_inclusive('\n').rev() {
        if !line.trim().is_empty() || !line.ends_with('\n') {
            break;
        }
        n += line.len();
    }
    n
}

/// The splice that replaces the one place `old` occurs inside the entity on
/// bytes `range` with `new`: a search-and-replace that only has to be
/// unique inside one entity.
///
/// Whole lines are matched first, tolerant of indentation drift: tabs and
/// spaces compare by column (a tab is 4, else 8, else 2 columns), and the
/// indentation shared by all of `old`'s lines may differ from the file's,
/// as long as each line's indentation relative to the others is the same.
/// Trailing whitespace and leading or trailing blank lines are ignored.
/// `new` is then re-indented the same way: the shift and the tab or space
/// style of the file. Only when no whole lines match is `old` looked up as
/// exact text (part of a line, overlapping hits counted), and `new` goes in
/// byte for byte. So a whole-line match wins over the same text mid-line.
/// When the matched lines' indentation is exactly `old`'s, `new` goes in
/// byte for byte too (multi-line strings untouched).
///
/// No match, or more than one, is an error naming the candidate lines;
/// nothing is ever guessed.
pub fn patch(src: &str, range: Range<usize>, old: &str, new: &str) -> Result<Splice, EditError> {
    let Range { start, end } = range;
    if start > end || end > src.len() || !src.is_char_boundary(start) || !src.is_char_boundary(end)
    {
        return Err(EditError::BadRange { start, end });
    }
    let old_lines = trimmed_lines(old);
    if old_lines.is_empty() {
        return Err(EditError::PatchEmpty);
    }
    let body = &src[start..end];
    let lines: Vec<(usize, &str)> = body
        .split_inclusive('\n')
        .scan(start, |at, l| {
            let here = *at;
            *at += l.len();
            Some((here, l))
        })
        .collect();

    let has_tab = old.contains('\t') || lines.iter().any(|(_, l)| leading_ws(l).contains('\t'));
    let widths: &[usize] = if has_tab { &[4, 8, 2] } else { &[4] };
    for &tw in widths {
        let found = line_matches(&lines, &old_lines, tw);
        match found.len() {
            0 => continue,
            1 => return line_splice(&lines, found[0], &old_lines, new, tw),
            _ => {
                return Err(EditError::PatchAmbiguous {
                    lines: found.iter().map(|&i| line_of(src, lines[i].0)).collect(),
                })
            }
        }
    }

    // No whole-line match: exact text, which may start or end mid-line.
    let crlf = body.contains("\r\n") && !old.contains('\r');
    let (old, new) = if crlf {
        (old.replace('\n', "\r\n"), new.replace('\n', "\r\n"))
    } else {
        (old.to_string(), new.to_string())
    };
    let exact = occurrences(body, &old, start);
    match exact.len() {
        1 => Ok(Splice::new(exact[0]..exact[0] + old.len(), new)),
        0 => {
            let first = old_lines[0].trim();
            Err(EditError::PatchNoMatch {
                near: lines
                    .iter()
                    .filter(|(_, l)| l.trim() == first)
                    .map(|&(at, _)| line_of(src, at))
                    .collect(),
            })
        }
        _ => Err(EditError::PatchAmbiguous {
            lines: exact.iter().map(|&at| line_of(src, at)).collect(),
        }),
    }
}

/// Offsets (plus `base`) where `needle` starts in `hay`, overlapping hits
/// included, so `0, 0` in `0, 0, 0` counts twice.
fn occurrences(hay: &str, needle: &str, base: usize) -> Vec<usize> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(i) = hay[from..].find(needle) {
        let at = from + i;
        out.push(base + at);
        from = at + hay[at..].chars().next().map_or(1, char::len_utf8);
    }
    out
}

/// `text`'s lines without line endings or trailing whitespace, leading and
/// trailing blank lines dropped.
fn trimmed_lines(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().map(str::trim_end).collect();
    let first = lines.iter().position(|l| !l.is_empty());
    let last = lines.iter().rposition(|l| !l.is_empty());
    match (first, last) {
        (Some(a), Some(b)) => lines[a..=b].to_vec(),
        _ => Vec::new(),
    }
}

fn leading_ws(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

/// Columns of `line`'s indentation, a tab counting `tw`.
fn cols(line: &str, tw: usize) -> usize {
    leading_ws(line)
        .chars()
        .fold(0, |c, ch| if ch == '\t' { c - c % tw + tw } else { c + 1 })
}

/// Smallest indentation, in columns, of the non-blank lines.
fn base_cols<'a>(lines: impl Iterator<Item = &'a str>, tw: usize) -> usize {
    lines
        .filter(|l| !l.trim().is_empty())
        .map(|l| cols(l, tw))
        .min()
        .unwrap_or(0)
}

/// Indices into `lines` where the run of `old` lines matches (see [`patch`]).
fn line_matches(lines: &[(usize, &str)], old: &[&str], tw: usize) -> Vec<usize> {
    let k = old.len();
    if k > lines.len() {
        return Vec::new();
    }
    let old_base = base_cols(old.iter().copied(), tw);
    (0..=lines.len() - k)
        .filter(|&i| {
            let win = &lines[i..i + k];
            let base = base_cols(win.iter().map(|(_, l)| *l), tw);
            win.iter().zip(old).all(|((_, l), o)| {
                let (lt, ot) = (l.trim(), o.trim());
                lt == ot && (lt.is_empty() || cols(l, tw) - base == cols(o, tw) - old_base)
            })
        })
        .collect()
}

/// The splice for a whole-line match at `lines[at..]`: `new`, re-indented
/// from `old`'s indentation to the file's.
fn line_splice(
    lines: &[(usize, &str)],
    at: usize,
    old: &[&str],
    new: &str,
    tw: usize,
) -> Result<Splice, EditError> {
    let win = &lines[at..at + old.len()];
    let from = win[0].0;
    let (last_at, last) = win[win.len() - 1];
    let to = last_at + last.len();
    let nl = if win[0].1.ends_with("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    // No drift: `old` is the file's text, so `new` goes in byte for byte
    // (bar line endings), strings and all.
    let drift = win
        .iter()
        .zip(old)
        .any(|((_, l), o)| !o.is_empty() && leading_ws(l) != leading_ws(o));
    let file_base = base_cols(win.iter().map(|(_, l)| *l), tw) as isize;
    let old_base = base_cols(old.iter().copied(), tw) as isize;
    let tabs = uses_tabs(lines, win);
    let new_lines = raw_lines(new);
    // With drift, a line the edit leaves alone keeps the file's bytes, so
    // mixed indentation (a tab-led doc comment line under space indent)
    // survives; only lines the edit adds or changes are re-indented.
    let kept = if drift {
        unchanged_lines(old, &new_lines)
    } else {
        Vec::new()
    };
    let mut out = String::with_capacity(new.len() + 16);
    for (j, l) in new_lines.into_iter().enumerate() {
        if !drift {
            out.push_str(l);
        } else if let Some(i) = kept.get(j).copied().flatten() {
            out.push_str(win[i].1.trim_end_matches(['\n', '\r']));
        } else if !l.trim().is_empty() {
            let want = file_base + cols(l, tw) as isize - old_base;
            if want < 0 {
                return Err(EditError::PatchDedent);
            }
            let want = want as usize;
            if tabs {
                out.push_str(&"\t".repeat(want / tw));
                out.push_str(&" ".repeat(want % tw));
            } else {
                out.push_str(&" ".repeat(want));
            }
            out.push_str(l.trim_start());
        }
        out.push_str(nl);
    }
    if !last.ends_with('\n') && out.ends_with(nl) {
        out.truncate(out.len() - nl.len());
    }
    Ok(Splice::new(from..to, out))
}

/// For each line of `new`, the index of the `old` line it leaves unchanged
/// (equal text, indentation included), else `None`: the common lines in
/// order, as a longest common subsequence. Lines shared at both ends are
/// paired first; the subsequence is searched only in a middle of bounded
/// size, so a huge rewrite costs no more than a re-indent.
fn unchanged_lines(old: &[&str], new: &[&str]) -> Vec<Option<usize>> {
    const MAX_CELLS: usize = 1 << 16;
    let same = |o: &str, n: &str| o == n.trim_end();
    let mut kept = vec![None; new.len()];
    let pre = old.iter().zip(new).take_while(|(o, n)| same(o, n)).count();
    let suf = old[pre..]
        .iter()
        .rev()
        .zip(new[pre..].iter().rev())
        .take_while(|(o, n)| same(o, n))
        .count();
    for (i, k) in kept.iter_mut().enumerate().take(pre) {
        *k = Some(i);
    }
    for t in 1..=suf {
        kept[new.len() - t] = Some(old.len() - t);
    }
    let (o, n) = (&old[pre..old.len() - suf], &new[pre..new.len() - suf]);
    if o.is_empty() || n.is_empty() || o.len().saturating_mul(n.len()) > MAX_CELLS {
        return kept;
    }
    // lcs[i][j]: length of the longest common subsequence of o[i..], n[j..].
    let w = n.len() + 1;
    let mut lcs = vec![0u32; (o.len() + 1) * w];
    for i in (0..o.len()).rev() {
        for j in (0..n.len()).rev() {
            lcs[i * w + j] = if same(o[i], n[j]) {
                lcs[(i + 1) * w + j + 1] + 1
            } else {
                lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
            };
        }
    }
    let (mut i, mut j) = (0, 0);
    while i < o.len() && j < n.len() {
        if same(o[i], n[j]) {
            kept[pre + j] = Some(pre + i);
            i += 1;
            j += 1;
        } else if lcs[(i + 1) * w + j] >= lcs[i * w + j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    kept
}

/// `text`'s lines without line endings, leading and trailing blank lines
/// dropped; everything else kept byte for byte.
fn raw_lines(text: &str) -> Vec<&str> {
    let lines: Vec<&str> = text.lines().collect();
    let first = lines.iter().position(|l| !l.trim().is_empty());
    let last = lines.iter().rposition(|l| !l.trim().is_empty());
    match (first, last) {
        (Some(a), Some(b)) => lines[a..=b].to_vec(),
        _ => Vec::new(),
    }
}

/// Whether re-indented lines use tabs: as the matched lines do, else as the
/// entity's first indented line after its first (its body) does. String
/// contents that start with a tab inside a space-indented file never decide.
fn uses_tabs(lines: &[(usize, &str)], win: &[(usize, &str)]) -> bool {
    win.iter()
        .chain(lines.iter().skip(1))
        .filter(|(_, l)| !l.trim().is_empty())
        .map(|(_, l)| leading_ws(l))
        .find(|ws| !ws.is_empty())
        .is_some_and(|ws| ws.starts_with('\t'))
}

/// Whether `name` can be an identifier in the languages yonk parses.
pub fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_alphabetic() || c == '_' || c == '$')
        && chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
}

/// Where to rename.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenameScope {
    /// The entity's own text: its definition and its recursive uses.
    Entity,
    /// Every identifier spelled `old` in the file.
    File,
}

/// The splices that rename identifier `old` to `new`: the syntax tree's
/// identifier nodes spelled `old` inside `range` (the entity) or the whole
/// file. Comments and strings are never touched. Fails when the entity
/// holds no such identifier (its definition must be one).
pub fn rename(
    lang: Language,
    src: &str,
    range: Range<usize>,
    old: &str,
    new: &str,
    scope: RenameScope,
) -> Result<Vec<Splice>, EditError> {
    if !is_identifier(new) {
        return Err(EditError::BadName(new.to_string()));
    }
    let offsets = identifier_offsets(lang, src, old).unwrap_or_default();
    if !offsets.iter().any(|at| range.contains(at)) {
        return Err(EditError::NoDefinition(old.to_string()));
    }
    Ok(offsets
        .into_iter()
        .filter(|at| scope == RenameScope::File || range.contains(at))
        .map(|at| Splice::new(at..at + old.len(), new))
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn span_of(src: &str, needle: &str) -> Range<usize> {
        let start = src.find(needle).unwrap();
        start..start + needle.len()
    }

    #[test]
    fn apply_orders_and_rejects_overlap() {
        let src = "abcdef";
        let out = apply(src, &[Splice::new(4..5, "E"), Splice::new(0..1, "A")]).unwrap();
        assert_eq!(out, "AbcdEf");
        assert_eq!(
            apply(src, &[Splice::new(0..3, ""), Splice::new(2..4, "")]),
            Err(EditError::Overlap(2, 3))
        );
        assert!(matches!(
            apply(src, &[Splice::new(3..9, "")]),
            Err(EditError::BadRange { .. })
        ));
        // Insertions at one point keep their order.
        let out = apply(src, &[Splice::new(3..3, "1"), Splice::new(3..3, "2")]).unwrap();
        assert_eq!(out, "abc12def");
    }

    #[test]
    fn reindent_table() {
        let cases: &[(&str, &str, &str)] = &[
            (
                "def f():\n    return 1\n",
                "    ",
                "    def f():\n        return 1\n",
            ),
            ("    a\n      b\n", "", "a\n  b\n"),
            ("\n\n  x  \n\n  y\n\n", "\t", "\tx  \n\n\ty\n"),
            // A line left of the first one (a raw string) is kept as is.
            (
                "    let s = r\"\nraw\n\";\n",
                "  ",
                "  let s = r\"\nraw\n\";\n",
            ),
            // Already at the target indent: unchanged.
            ("  f() {\n    x\n  }\n", "  ", "  f() {\n    x\n  }\n"),
            ("a\r\n  b\r\n", "  ", "  a\r\n    b\r\n"),
            ("   \n", "  ", ""),
            ("no newline", "", "no newline\n"),
        ];
        for (text, indent, want) in cases {
            assert_eq!(
                &reindent(text, indent),
                want,
                "reindent({text:?}, {indent:?})"
            );
        }
    }

    #[test]
    fn indent_of_skips_blank_lines() {
        let src = "class A:\n\n    def f(self):\n        pass\n";
        assert_eq!(indent_of(src, src.find("\n\n").unwrap() + 1), "    ");
        assert_eq!(indent_of(src, 0), "");
    }

    #[test]
    fn replace_keeps_indentation() {
        let src = "class A {\n  m() {\n    return 1;\n  }\n}\n";
        let range = span_of(src, "  m() {\n    return 1;\n  }\n");
        let s = replace(src, range, "m() {\n  return 2;\n}");
        let out = apply(src, &[s]).unwrap();
        assert_eq!(out, "class A {\n  m() {\n    return 2;\n  }\n}\n");
        verify(Language::TypeScript, &out).unwrap();
    }

    /// An entity can end mid-line (a one-line Python class's header does).
    /// Replacing it must not break the line, which would move `x` out of `A`.
    #[test]
    fn replace_mid_line_adds_no_newline() {
        let lang = Language::Python;
        let keys = |src: &str| -> Vec<_> {
            let entities = verify(lang, src).unwrap();
            entities.into_iter().map(|e| (e.kind, e.name)).collect()
        };
        for src in ["class A: x = 1\n", "class A: x = 1\r\n"] {
            let entities = verify(lang, src).unwrap();
            let span = entities
                .iter()
                .find(|e| e.name == "A")
                .unwrap()
                .span
                .clone();
            assert!(!src[..span.end].ends_with('\n'), "{span:?}");
            let own = &src[span.clone()];
            let out = apply(src, &[replace(src, span.clone(), own)]).unwrap();
            assert_eq!(out, src);
            assert_eq!(keys(&out), keys(src));
        }
        // Only the line ending `reindent` ends with goes, `\r\n` as a whole.
        assert_eq!(replace("a b\r\n", 0..1, "c\r\nd\r\n").text, "c\r\nd");
        // Whole lines keep theirs, and one is still added at the end of a
        // file without a final newline.
        assert_eq!(replace("a\nb\n", 0..2, "c").text, "c\n");
        assert_eq!(replace("a\nb", 2..3, "c").text, "c\n");
        // An insertion at the start of a line is whole lines too.
        assert_eq!(replace("a\n", 0..0, "c").text, "c\n");
    }

    #[test]
    fn insert_after_copies_gap() {
        let src = "def a():\n    pass\n\n\ndef b():\n    pass\n";
        let range = span_of(src, "def a():\n    pass\n");
        let out = apply(src, &[insert_after(src, range, "def c():\n    pass")]).unwrap();
        assert_eq!(
            out,
            "def a():\n    pass\n\n\ndef c():\n    pass\n\n\ndef b():\n    pass\n"
        );
        // Last entity of the file: gap copied from before it.
        let range = span_of(src, "def b():\n    pass\n");
        let out = apply(src, &[insert_after(src, range, "def c():\n    pass\n")]).unwrap();
        assert!(
            out.ends_with("def b():\n    pass\n\n\ndef c():\n    pass\n"),
            "{out}"
        );
    }

    #[test]
    fn insert_before_at_indent() {
        let src = "class A {\n  m() {}\n}\n";
        let range = span_of(src, "  m() {}\n");
        let out = apply(src, &[insert_before(src, range, "n() {}")]).unwrap();
        assert_eq!(out, "class A {\n  n() {}\n\n  m() {}\n}\n");
    }

    #[test]
    fn delete_takes_one_gap() {
        let src = "func a() {}\n\nfunc b() {}\n\nfunc c() {}\n";
        let mid = span_of(src, "func b() {}\n");
        assert_eq!(
            apply(src, &[delete(src, mid)]).unwrap(),
            "func a() {}\n\nfunc c() {}\n"
        );
        let last = span_of(src, "func c() {}\n");
        assert_eq!(
            apply(src, &[delete(src, last)]).unwrap(),
            "func a() {}\n\nfunc b() {}\n"
        );
        let src = "class A {\n  a() {}\n\n  b() {}\n}\n";
        let last = span_of(src, "  b() {}\n");
        assert_eq!(
            apply(src, &[delete(src, last)]).unwrap(),
            "class A {\n  a() {}\n}\n"
        );
    }

    #[test]
    fn verify_reports_line() {
        assert!(matches!(
            verify(Language::Python, "def f():\n    return (\n"),
            Err(EditError::Syntax { .. })
        ));
        assert!(verify(Language::Go, "package p\n\nfunc f() {}\n").is_ok());
    }

    #[test]
    fn rename_skips_comments_and_strings() {
        let src = "// add things\nfunction add(a) { return a ? add(a - 1) : \"add\"; }\nadd(1);\n";
        let range = span_of(
            src,
            "function add(a) { return a ? add(a - 1) : \"add\"; }\n",
        );
        let lang = Language::JavaScript;
        let entity = rename(lang, src, range.clone(), "add", "sum", RenameScope::Entity).unwrap();
        assert_eq!(
            apply(src, &entity).unwrap(),
            "// add things\nfunction sum(a) { return a ? sum(a - 1) : \"add\"; }\nadd(1);\n"
        );
        let file = rename(lang, src, range.clone(), "add", "sum", RenameScope::File).unwrap();
        assert!(apply(src, &file).unwrap().ends_with("\nsum(1);\n"));
        assert_eq!(
            rename(lang, src, range.clone(), "add", "1x", RenameScope::Entity),
            Err(EditError::BadName("1x".into()))
        );
        assert_eq!(
            rename(lang, src, range, "nope", "x", RenameScope::Entity),
            Err(EditError::NoDefinition("nope".into()))
        );
    }

    /// `patch` on the whole of `src` as the entity: the edited source, or
    /// the error.
    fn patched(src: &str, old: &str, new: &str) -> Result<String, EditError> {
        let s = patch(src, 0..src.len(), old, new)?;
        Ok(apply(src, &[s]).unwrap())
    }

    #[test]
    fn patch_table() {
        struct Case {
            what: &'static str,
            lang: Language,
            src: &'static str,
            old: &'static str,
            new: &'static str,
            want: Result<&'static str, EditError>,
        }
        let go = "func F(a int) int {\n\tif a > 0 {\n\t\treturn a\n\t}\n\treturn 0\n}\n";
        let py = "def f(a):\n    if a:\n        return a\n    return 0\n";
        let ts = "class A {\n  m(a: number) {\n    if (a) {\n      return a;\n    }\n    return 0;\n  }\n}\n";
        let cases = [
            Case {
                what: "unique exact lines",
                lang: Language::Python,
                src: py,
                old: "    return 0\n",
                new: "    return -1\n",
                want: Ok("def f(a):\n    if a:\n        return a\n    return -1\n"),
            },
            Case {
                what: "python stripped indent, new re-indented",
                lang: Language::Python,
                src: py,
                old: "if a:\n    return a",
                new: "if a:\n    log(a)\n    return a",
                want: Ok("def f(a):\n    if a:\n        log(a)\n        return a\n    return 0\n"),
            },
            Case {
                what: "go: tabs drifted to 4 spaces, tabs kept",
                lang: Language::Go,
                src: go,
                old: "    }\n    return 0\n}",
                new: "    }\n    // edited\n    return 0\n}",
                want: Ok("func F(a int) int {\n\tif a > 0 {\n\t\treturn a\n\t}\n\t// edited\n\treturn 0\n}\n"),
            },
            Case {
                what: "go: tabs drifted to 4 spaces and indent stripped",
                lang: Language::Go,
                src: go,
                old: "if a > 0 {\n    return a\n}",
                new: "if a > 1 {\n    return a\n}",
                want: Ok("func F(a int) int {\n\tif a > 1 {\n\t\treturn a\n\t}\n\treturn 0\n}\n"),
            },
            Case {
                what: "ts: stripped indent",
                lang: Language::TypeScript,
                src: ts,
                old: "  }\n  return 0;\n",
                new: "  }\n  return -1;\n",
                want: Ok("class A {\n  m(a: number) {\n    if (a) {\n      return a;\n    }\n    return -1;\n  }\n}\n"),
            },
            Case {
                what: "ts: part of a line, exact",
                lang: Language::TypeScript,
                src: ts,
                old: "m(a: number)",
                new: "m(a: number, b = 1)",
                want: Ok("class A {\n  m(a: number, b = 1) {\n    if (a) {\n      return a;\n    }\n    return 0;\n  }\n}\n"),
            },
            Case {
                what: "no match lists the first line's places",
                lang: Language::Python,
                src: py,
                old: "if a:\n    return b",
                new: "x",
                want: Err(EditError::PatchNoMatch { near: vec![2] }),
            },
            Case {
                what: "no match at all",
                lang: Language::Go,
                src: go,
                old: "panic(a)",
                new: "x",
                want: Err(EditError::PatchNoMatch { near: vec![] }),
            },
            Case {
                what: "relative indentation must agree",
                lang: Language::Python,
                src: py,
                old: "if a:\nreturn a",
                new: "x",
                want: Err(EditError::PatchNoMatch { near: vec![2] }),
            },
            Case {
                what: "several whole-line matches",
                lang: Language::TypeScript,
                src: ts,
                old: "}",
                new: "x",
                want: Err(EditError::PatchAmbiguous { lines: vec![5, 7, 8] }),
            },
            Case {
                what: "several exact matches",
                lang: Language::Go,
                src: go,
                old: "return",
                new: "x",
                want: Err(EditError::PatchAmbiguous { lines: vec![3, 5] }),
            },
            Case {
                what: "blank old text",
                lang: Language::Go,
                src: go,
                old: " \n\t\n",
                new: "x",
                want: Err(EditError::PatchEmpty),
            },
            Case {
                what: "blank new text deletes the lines",
                lang: Language::Python,
                src: py,
                old: "if a:\n    return a\n",
                new: "",
                want: Ok("def f(a):\n    return 0\n"),
            },
        ];
        for c in cases {
            let got = patched(c.src, c.old, c.new);
            assert_eq!(got.as_deref().map_err(Clone::clone), c.want, "{}", c.what);
            if let Ok(out) = got {
                verify(c.lang, &out).unwrap_or_else(|e| panic!("{}: {e}\n{out}", c.what));
            }
        }
    }

    #[test]
    fn patch_stays_inside_the_entity() {
        // `return 0` is unique in `g` though not in the file.
        let src = "def f():\n    return 0\n\n\ndef g():\n    x = 1\n    return 0\n";
        let g = span_of(src, "def g():\n    x = 1\n    return 0\n");
        let s = patch(src, g, "return 0", "return x").unwrap();
        assert_eq!(
            apply(src, &[s]).unwrap(),
            "def f():\n    return 0\n\n\ndef g():\n    x = 1\n    return x\n"
        );
    }

    #[test]
    fn patch_keeps_crlf_and_missing_final_newline() {
        let src = "func F() {\r\n\treturn\r\n}";
        let out = patched(src, "    return\n}", "    x()\n        return\n}").unwrap();
        assert_eq!(out, "func F() {\r\n\tx()\r\n\t\treturn\r\n}");
        let src = "def f():\n    return 0";
        assert_eq!(
            patched(src, "return 0", "return 1").unwrap(),
            "def f():\n    return 1"
        );
    }

    #[test]
    fn patch_error_messages_name_lines() {
        let e = EditError::PatchAmbiguous { lines: vec![3, 9] };
        assert!(e.to_string().contains("2 places") && e.to_string().contains("3, 9"));
        let e = EditError::PatchNoMatch {
            near: (1..=12).collect(),
        };
        assert!(e.to_string().contains("and 2 more"), "{e}");
        assert!(patch("abc", 2..9, "a", "b").is_err());
    }

    /// With drift, lines the edit leaves alone keep the file's bytes:
    /// a tab-led doc comment line under space indent (Chart.js) stays
    /// tab-led whether the agent's copy has tabs as spaces or the shared
    /// indent stripped. Only added or changed lines are re-indented.
    #[test]
    fn patch_keeps_unchanged_mixed_indent_lines() {
        let src = "class A {\n  /**\n\t * Doc\n\t */\n  has(c) {\n    return c > 0;\n  }\n}\n";
        let want = "class A {\n  /**\n\t * Doc\n\t */\n  has(c) {\n    return c > 0;\n    // edited\n  }\n}\n";
        let tabs = "  /**\n     * Doc\n     */\n  has(c) {\n    return c > 0;\n  }";
        let tabs_new =
            "  /**\n     * Doc\n     */\n  has(c) {\n    return c > 0;\n    // edited\n  }";
        // Two columns stripped from every line: a tab is 4 columns, so the
        // tab-led lines keep 3.
        let dedent = "/**\n   * Doc\n   */\nhas(c) {\n  return c > 0;\n}";
        let dedent_new = "/**\n   * Doc\n   */\nhas(c) {\n  return c > 0;\n  // edited\n}";
        for (what, old, new) in [("tabs", tabs, tabs_new), ("dedent", dedent, dedent_new)] {
            let out = patched(src, old, new).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(out, want, "{what}");
            verify(Language::TypeScript, &out).unwrap();
        }
        // Two characters stripped instead ("\t " gone) breaks the relative
        // indentation under every tab width: refused, never guessed.
        let mangled = "/**\n* Doc\n*/\nhas(c) {\n  return c > 0;\n}";
        assert_eq!(
            patched(src, mangled, dedent_new),
            Err(EditError::PatchNoMatch { near: vec![2] })
        );
        // An unchanged line between changed ones keeps its bytes too; a
        // changed one is re-indented in the file's style.
        let src = "func F() {\n\ta()\n\t// \tnote\n\tb()\n}\n";
        let out = patched(src, "a()\n// \tnote\nb()", "a(1)\n// \tnote\nb(1)").unwrap();
        assert_eq!(out, "func F() {\n\ta(1)\n\t// \tnote\n\tb(1)\n}\n");
        let src = "def f():\n    a()\n\n    b()\n";
        let out = patched(src, "a()\n\nb()", "a()\n\nif x:\n    b()").unwrap();
        assert_eq!(out, "def f():\n    a()\n\n    if x:\n        b()\n");
        // Moving a line to another indentation is a change, not a keep.
        let src = "def f():\n    if x:\n        a()\n    b()\n";
        let out = patched(src, "if x:\n    a()\nb()", "if x:\n    a()\n    b()").unwrap();
        assert_eq!(out, "def f():\n    if x:\n        a()\n        b()\n");
    }

    #[test]
    fn unchanged_lines_pairs_common_lines_in_order() {
        let old = ["a", "b", "c", "d", "e"];
        let new = ["a", "x", "c", "y", "e", "f"];
        assert_eq!(
            unchanged_lines(&old, &new),
            vec![Some(0), None, Some(2), None, Some(4), None]
        );
        assert_eq!(unchanged_lines(&[], &["a"]), vec![None]);
        assert_eq!(unchanged_lines(&["a"], &[]), Vec::<Option<usize>>::new());
        // Past the size bound only the shared ends are paired.
        let big_old: Vec<&str> = (0..300)
            .map(|i| if i % 2 == 0 { "o" } else { "p" })
            .collect();
        let mut big_new = vec!["o"];
        big_new.extend(std::iter::repeat_n("q", 299));
        big_new.push("p");
        let kept = unchanged_lines(&big_old, &big_new);
        assert_eq!(kept[0], Some(0));
        assert_eq!(kept[300], Some(299));
        assert!(kept[1..300].iter().all(Option::is_none));
    }

    /// The review's false-clean cases: each is refused or left intact.
    #[test]
    fn patch_never_edits_wrongly() {
        // Overlapping exact hits are two matches.
        assert_eq!(
            patched("return g(0, 0, 0)\n", "0, 0", "1, 1"),
            Err(EditError::PatchAmbiguous { lines: vec![1, 1] })
        );
        // A tab-led line inside a string doesn't make a space file use tabs.
        let src = "def f(a):\n    s = \"\"\"\n\tdoc\n\"\"\"\n    return a\n";
        let out = patched(src, "return a", "if a:\n    a += 1\nreturn a").unwrap();
        assert!(
            out.ends_with("\n    if a:\n        a += 1\n    return a\n"),
            "{out:?}"
        );
        // No drift: new text goes in byte for byte, raw strings included.
        let src = "func F() string {\n\treturn \"a\"\n}\n";
        let out = patched(src, "\treturn \"a\"", "\treturn `x\n    indented`").unwrap();
        assert_eq!(out, "func F() string {\n\treturn `x\n    indented`\n}\n");
        verify(Language::Go, &out).unwrap();
        let src = "class A:\n    def m(self):\n        return 1\n";
        let out = patched(src, "        return 1", "        return \"\"\"a\n  b\"\"\"").unwrap();
        assert_eq!(
            out,
            "class A:\n    def m(self):\n        return \"\"\"a\n  b\"\"\"\n"
        );
        // Dedenting past column 0 is refused, not clamped.
        let src = "def f():\n    c()\n";
        assert_eq!(
            patched(src, "        c()", "        c()\nd()"),
            Err(EditError::PatchDedent)
        );
        // CRLF file, exact mid-line text across lines.
        let src = "func F() {\r\n\ta := 1; b := 2\r\n\treturn\r\n}\r\n";
        assert_eq!(
            patched(src, "b := 2\n\tret", "b := 3\n\tret").unwrap(),
            "func F() {\r\n\ta := 1; b := 3\r\n\treturn\r\n}\r\n"
        );
    }
}
