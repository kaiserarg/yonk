//! A statement that one side added below a definition and that a clean merge
//! wrote above it.
//!
//! When the other side moves code over that definition, a line diff can take
//! the definition for what moved, and the statement goes up with the code
//! around it. It then runs before the function or class it was written after.
//! Where the moved code is one of several copies, the units can't be paired,
//! and git's line merge, which does this, has the last word. The lines that
//! the copies share say nothing about places, so this looks at the lines of
//! the statement that no other code has.

use super::{comments, from_header, short_name, split_member};
use super::{Entity, EntityKind, Sources};
use crate::parse::Parsed;
use crate::Language;
use std::collections::HashMap;
use std::ops::Range;

/// Words that start a line which goes on with the statement above it.
const GOES_ON: &[&str] = &[
    "case", "catch", "default", "elif", "else", "except", "finally",
];

/// How often a text has a line, and the number of the first one.
type Lines<'a> = HashMap<&'a str, (usize, usize)>;

fn lines(text: &str) -> Lines<'_> {
    let mut out = Lines::new();
    for (n, line) in text.lines().enumerate() {
        out.entry(line.trim_end()).or_insert((0, n)).0 += 1;
    }
    out
}

/// Where a text has a line, if it is there once.
fn once(lines: &Lines, line: &str) -> Option<usize> {
    lines.get(line).filter(|(n, _)| *n == 1).map(|(_, at)| *at)
}

fn count(lines: &Lines, line: &str) -> usize {
    lines.get(line).map_or(0, |(n, _)| *n)
}

/// Whether `line` starts a top-level statement: not indented, not a comment,
/// and not the next part of the statement above it.
fn starts(line: &str, openers: &[&str]) -> bool {
    let word = line
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next();
    line.starts_with(|c: char| c.is_alphanumeric() || "_$([@'\"`".contains(c))
        && line.contains(char::is_alphanumeric)
        && !openers.iter().any(|o| line.starts_with(o))
        && !word.is_some_and(|w| GOES_ON.contains(&w))
}

/// The top-level statements without a unit that stays, as line numbers: those
/// between definitions, and those with a key that base doesn't have.
fn statements(v: &[Entity], base: &[Entity], text: &str, openers: &[&str]) -> Vec<Range<usize>> {
    let all: Vec<&str> = text.lines().collect();
    let mut out: Vec<Range<usize>> = Vec::new();
    // Entities are in order: count the lines on from the last one.
    let (mut at, mut line) = (0, 0);
    for e in v {
        let loose = match e.kind {
            EntityKind::Interstitial => true,
            EntityKind::Statement => !base.iter().any(|b| b.key() == e.key()),
            _ => false,
        };
        let mut to = |end: usize| {
            line += text.get(at..end).map_or(0, |t| t.matches('\n').count());
            at = at.max(end);
            line
        };
        // A line that the span shares with the code before it isn't its own.
        let ends_line = |at: usize| text.get(..at).is_some_and(|t| t.ends_with('\n'));
        let first = to(e.span.start) + usize::from(e.span.start > 0 && !ends_line(e.span.start));
        let last = to(e.span.end) + usize::from(!ends_line(e.span.end));
        if !loose {
            continue;
        }
        let mut open = false;
        for n in first..last {
            let Some(code) = all.get(n) else { break };
            if starts(code, openers) {
                out.push(n..n + 1);
                open = true;
            } else if let Some(s) = out.last_mut().filter(|_| open) {
                s.end = n + 1;
            }
        }
    }
    out
}

/// Whether `merged` has a statement that one side added above a function or a
/// class that it is below on that side, though that is not where the code
/// around it went.
///
/// The other side may have moved that code: then the statement is right
/// between its two neighbours, unless there is also a place that is in the
/// side's order with everything. Code with an edit has new lines too, but
/// where the other side moved it up, the edit goes with it.
pub(super) fn came_above(lang: Language, src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    // Elsewhere no statement runs at top level.
    if !["python", "typescript", "tsx", "javascript"].contains(&lang.name()) {
        return false;
    }
    let openers = comments::openers(lang).unwrap_or_default();
    let units = parses.map(|p| p.entities.as_slice());
    let [b, o, t] = units;
    let base = lines(src.base);
    let mut rest = None;
    for (mine, text, v) in [(1, src.ours, o), (2, src.theirs, t)] {
        let own = lines(text);
        let all: Vec<&str> = text.lines().map(str::trim_end).collect();
        let mut added = statements(v, b, text, openers);
        added.retain(|s| {
            all.get(s.start)
                .is_some_and(|l| count(&own, l) > count(&base, l))
        });
        if added.is_empty() {
            continue;
        }
        // The other texts, only for the merges that get here.
        let [ours, theirs, result] =
            rest.get_or_insert_with(|| [lines(src.ours), lines(src.theirs), lines(merged)]);
        let other = if mine == 1 { &*theirs } else { &*ours };
        let definitions: Vec<(usize, usize, &str)> = v
            .iter()
            .filter(|e| matches!(e.kind, EntityKind::Function | EntityKind::Class))
            .filter(|e| split_member(&e.name).is_none())
            .filter_map(|e| {
                let name = short_name(&e.name);
                let code = from_header(text.get(e.span.clone())?, name);
                let header = code.lines().next()?.trim_end();
                once(other, header)?;
                Some((once(&own, header)?, once(result, header)?, header))
            })
            .collect();
        // The top-level lines that tell places, in this side's order: where
        // each is on this side and in the merge.
        let anchors: Vec<(usize, usize)> = all
            .iter()
            .enumerate()
            .filter(|(_, l)| starts(l, openers) && count(&own, l) == 1 && count(other, l) == 1)
            .filter_map(|(n, l)| Some((n, once(result, l)?)))
            .collect();
        for s in added {
            let new = s.clone().filter_map(|n| {
                let line = *all.get(n)?;
                let telling = line.contains(char::is_alphanumeric)
                    && count(&own, line) == 1
                    && count(&base, line) == 0
                    && count(other, line) == 0;
                once(result, line).filter(|_| telling)
            });
            for at in new {
                let above = definitions
                    .iter()
                    .filter(|(there, here, _)| *there < s.start && *here > at);
                let mut above = above.peekable();
                if above.peek().is_none() {
                    continue;
                }
                let split = anchors.partition_point(|(n, _)| *n < s.start);
                let (up, down) = anchors.split_at(split);
                let bracketed = up.last().map_or(true, |(_, n)| *n < at)
                    && down.first().map_or(true, |(_, n)| *n > at);
                let highest = up.iter().map(|(_, n)| *n).max();
                let fits = highest < down.iter().map(|(_, n)| *n).min().or(Some(usize::MAX));
                let moved_edit =
                    |header: &str| edit_moved(src.base, [&base, &own], other, header, openers);
                if (!bracketed || fits) && above.any(|(.., header)| !moved_edit(header)) {
                    return true;
                }
            }
        }
    }
    false
}

/// Whether a statement of base below `header` is gone from a side, and is
/// above it on the other: what this side added can be that statement, edited.
fn edit_moved(
    text: &str,
    [base, own]: [&Lines; 2],
    other: &Lines,
    header: &str,
    openers: &[&str],
) -> bool {
    let (Some(was), Some(is)) = (once(base, header), once(other, header)) else {
        return false;
    };
    let below = text.lines().skip(was + 1).map(str::trim_end);
    below
        .filter(|l| starts(l, openers) && count(own, l) < count(base, l))
        .any(|l| other.get(l).is_some_and(|(_, at)| *at < is))
}
