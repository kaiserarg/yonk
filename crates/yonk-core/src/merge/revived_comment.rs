//! A stand-alone comment that one side deleted and the merge brought back.
//!
//! ```text
//! base            ours            theirs
//! function f()    function f()    // note
//! // note                         function g()
//! ```
//!
//! Theirs deletes the function above the comment and adds one below it. A
//! line diff then reads `// note` as the line that stayed, and ours' deletion
//! of it as beside that, so `git merge-file` merges cleanly and the comment is
//! back. In a merge that conflicts elsewhere it is back outside the markers,
//! where nobody looks.
//!
//! [`check`] reads the merged text, whichever path made it, and puts the
//! comment in a conflict of its own: taking a side keeps or drops it, as that
//! side did. Where a line of the comment is anywhere else in a version, it is
//! not certain which copy was deleted, and nothing is said
//! ([`comments::misplaced`](super::comments::misplaced) looks at those).

use super::comments::{host_paragraphs, only_comments};
use super::{whole_conflict, Sources};
use crate::line::{self, DEFAULT_MARKER_SIZE, MAX_MARKER_SIZE};
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// A line outside the conflicts of a merged text and where it is; `None` stands
/// for a conflict.
type Row<'a> = Option<(Range<usize>, &'a str)>;

/// `merged` with a conflict around each comment that is back, and how many
/// those are. `None` when there is none, or when the conflict markers that
/// `merged` already has can't be read. `openers` are
/// [`comments::openers`](super::comments::openers) of the file's language.
pub(super) fn check(
    src: Sources,
    merged: &str,
    openers: &[&str],
    opts: &line::MergeOptions,
) -> Option<(String, usize)> {
    // Base's, and a side's: a side can part a comment from the code it was on.
    let mut seen = HashSet::new();
    let comments: Vec<&str> = [src.base, src.ours, src.theirs]
        .into_iter()
        .flat_map(host_paragraphs)
        .filter(|p| openers.iter().any(|o| p.starts_with(o)) && only_comments(p, openers))
        .filter(|p| seen.insert(p.trim_end()))
        .collect();
    if comments.is_empty() {
        return None;
    }
    let [base, ours, theirs] = [src.base, src.ours, src.theirs].map(counts);
    let mut settled = None;
    let mut found: Vec<(Range<usize>, &str, bool)> = Vec::new();
    for comment in comments {
        let all = |lines: &HashMap<&str, usize>, n: usize| {
            let mut words = comment.lines().map(str::trim).filter(|l| has_word(l));
            words.all(|l| lines.get(l).copied().unwrap_or(0) == n)
        };
        if !comment.contains(char::is_alphanumeric) || !all(&base, 1) {
            continue;
        }
        let by_ours = all(&ours, 0) && all(&theirs, 1);
        if !by_ours && !(all(&theirs, 0) && all(&ours, 1)) {
            continue;
        }
        if settled.is_none() {
            settled = Some(outside_conflicts(merged, opts.marker_size)?);
        }
        let at = settled.as_deref().and_then(|rows| place(rows, comment));
        found.extend(at.map(|at| (at, comment, by_ours)));
    }
    if found.is_empty() {
        return None;
    }
    // The longest first where two are in one place.
    found.sort_by_key(|(at, ..)| (at.start, std::cmp::Reverse(at.end)));
    let mut end = 0;
    found.retain(|(at, ..)| {
        let apart = at.start >= end;
        end = end.max(at.end);
        apart
    });
    let mut out = String::with_capacity(merged.len() + 128 * found.len());
    let mut from = 0;
    for (at, comment, by_ours) in &found {
        out.push_str(merged.get(from..at.start)?);
        let kept = merged.get(at.clone())?;
        let (ours, theirs) = if *by_ours { ("", kept) } else { (kept, "") };
        whole_conflict(&mut out, opts, &ended(comment), ours, theirs);
        from = at.end;
    }
    out.push_str(merged.get(from..)?);
    Some((out, found.len()))
}

/// How often each trimmed line is in `text`.
fn counts(text: &str) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for line in text.lines() {
        *out.entry(line.trim()).or_default() += 1;
    }
    out
}

/// Whether `line` says something: a rule or a bare `/*` can be anywhere.
fn has_word(line: &str) -> bool {
    line.contains(char::is_alphanumeric)
}

/// `text`, ending its last line: a marker follows it.
fn ended(text: &str) -> String {
    let eol = if text.ends_with('\n') { "" } else { "\n" };
    [text, eol].concat()
}

/// The lines of `merged` outside its conflict blocks, with where they are, and
/// `None` in place of each block. `None` for markers that don't pair up.
fn outside_conflicts(merged: &str, size: usize) -> Option<Vec<Row<'_>>> {
    let width = match size {
        0 => DEFAULT_MARKER_SIZE,
        n => n.min(MAX_MARKER_SIZE),
    };
    // As the merge writes them: exactly `width` long, then a label or nothing.
    let marker = |line: &str, c: char| {
        let rest = line.trim_start_matches(c);
        line.len() - rest.len() == width && (rest.trim_end().is_empty() || rest.starts_with(' '))
    };
    let mut out = Vec::new();
    let (mut at, mut inside) = (0, false);
    for line in merged.split_inclusive('\n') {
        let span = at..at + line.len();
        at = span.end;
        if marker(line, '<') {
            if inside {
                return None;
            }
            inside = true;
            out.push(None);
        } else if marker(line, '>') {
            if !inside {
                return None;
            }
            inside = false;
        } else if !inside {
            out.push(Some((span, line)));
        }
    }
    (!inside).then_some(out)
}

/// The trimmed line of `row`.
fn text<'a>(row: &Row<'a>) -> Option<&'a str> {
    row.as_ref().map(|(_, line)| line.trim())
}

/// Where the lines of `comment` are in `rows`, one after the other, with the
/// blank line below them when there is one above too (or nothing), so that
/// dropping the comment leaves no blank line behind.
fn place(rows: &[Row], comment: &str) -> Option<Range<usize>> {
    let lines: Vec<&str> = comment.lines().map(str::trim).collect();
    let first = rows.windows(lines.len()).position(|w| {
        w.iter()
            .zip(&lines)
            .all(|(row, line)| text(row) == Some(line))
    })?;
    let mut last = first + lines.len() - 1;
    let open = first == 0 || rows.get(first - 1).and_then(text) == Some("");
    if open && rows.get(last + 1).and_then(text) == Some("") {
        last += 1;
    }
    let (start, end) = (rows.get(first)?.as_ref()?, rows.get(last)?.as_ref()?);
    Some(start.0.start..end.0.end)
}
