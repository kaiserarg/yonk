//! A comment right above a definition that one side cut off from it, by
//! putting code between the two.
//!
//! The comment is part of the definition's unit in base, and of another unit
//! (the added code, or what is before it) on that side. To the unit merge that
//! reads as "deleted here, added there", so it doesn't see that the other side
//! deleted or reworded the very same comment, or cut it off as well: the
//! comment then comes back, or is there twice. The lines between definitions
//! can't show it either, as base has no such line there. [`miscounted`] counts
//! the comment's lines in the whole files instead, and [`miscounted_conflict`]
//! does when something else in the file conflicts.
//!
//! A comment between definitions can get lost the same way: one side deletes
//! it, the other rewords it and adds a definition right below, which takes the
//! comment into its unit. [`reworded_above_added`] looks for that.

use super::decorators::{starts_one, Scan};
use crate::line::{diff_ranges, DiffAlgorithm, DEFAULT_MARKER_SIZE, MAX_MARKER_SIZE};
use crate::matching::{EntityChange, Sources};
use crate::{Entity, EntityKind, Language};
use std::collections::{HashMap, HashSet};

/// Whether `merged`, a clean unit merge, has a line of such a comment more or
/// less often than the two sides allow: a side that has it as often as base
/// changed nothing about that number, so the other side's number counts.
/// `units` are those of base, ours and theirs that `changes` pairs.
pub(super) fn miscounted(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    merged: &str,
) -> bool {
    let times = |line: &str| [merged.lines().filter(|l| l.trim() == line).count(); 2];
    !wrong_lines(lang, changes, units, src, times, true).is_empty()
}

/// [`miscounted`] for a merge with conflicts, whose markers are `size` long:
/// whether no way to pick a side of each conflict has such a line as often as
/// it must be there, so that it is wrong outside the markers. Gives the
/// changes that hold the comment on a side that cut it off, for the merge to
/// conflict (none when no unit took it over), or `None` when all is well.
pub(super) fn miscounted_conflict(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    merged: &str,
    size: usize,
) -> Option<HashSet<usize>> {
    let times = |line: &str| times_left(merged, line, size);
    let wrong = wrong_lines(lang, changes, units, src, times, false);
    if wrong.is_empty() {
        return None;
    }
    let files = [src.base, src.ours, src.theirs];
    let holders = changes.iter().enumerate().filter(|(_, c)| {
        let count = |version: usize, i: Option<usize>, line: &str| {
            let unit = i.and_then(|i| files[version].get(units[version].get(i)?.span.clone()));
            unit.map_or(0, |text| text.lines().filter(|l| l.trim() == line).count())
        };
        wrong.iter().any(|(line, cut)| {
            let was = count(0, c.base, line);
            cut[0] && count(1, c.ours.index, line) > was
                || cut[1] && count(2, c.theirs.index, line) > was
        })
    });
    Some(holders.map(|(i, _)| i).collect())
}

/// The lines of comments cut off from their definition that the merge has too
/// often or not often enough, each with the sides that cut it off. `times`
/// gives the fewest and the most times the merge can have a line. With
/// `first`, it stops at the first one.
fn wrong_lines<'a>(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources<'a>,
    times: impl Fn(&str) -> [usize; 2],
    first: bool,
) -> Vec<(&'a str, [bool; 2])> {
    let files = [src.base, src.ours, src.theirs];
    let unit = |version: usize, i: Option<usize>| {
        let span = units[version].get(i?)?.span.clone();
        files[version].get(span)
    };
    // Lines already counted: the same one can stand above many definitions.
    let mut counted = HashMap::new();
    let mut wrong = Vec::new();
    for c in changes {
        let Some(was) = unit(0, c.base) else {
            continue;
        };
        let now = [unit(1, c.ours.index), unit(2, c.theirs.index)].map(|t| t.unwrap_or(""));
        if now == [was; 2] {
            continue;
        }
        let above = lines_above(lang, was);
        if above.is_empty() {
            continue;
        }
        let now = now.map(|t| lines_above(lang, t));
        for line in &above {
            let in_unit = |v: &[&str]| v.iter().filter(|l| *l == line).count();
            let gone = now.each_ref().map(|v| in_unit(v) < in_unit(&above));
            if gone == [false; 2] {
                continue;
            }
            let count = |text: &str| text.lines().filter(|l| l.trim() == *line).count();
            let ([b, o, t], [low, high]) = *counted
                .entry(*line)
                .or_insert_with(|| (files.map(count), times(line)));
            // Gone from above the definition, but not from the file.
            let cut = [gone[0] && o >= b, gone[1] && t >= b];
            let off = |want: usize| want < low || want > high;
            if cut != [false; 2] && (o == b && off(t) || t == b && off(o)) {
                wrong.push((*line, cut));
                if first {
                    return wrong;
                }
            }
        }
    }
    wrong
}

/// The fewest and the most times `line` is in `merged` once each of its
/// conflicts is settled by picking a side.
fn times_left(merged: &str, line: &str, size: usize) -> [usize; 2] {
    let width = match size {
        0 => DEFAULT_MARKER_SIZE,
        n => n.min(MAX_MARKER_SIZE),
    };
    // Outside conflicts, in ours', in base's and in theirs' part of one.
    let (mut outside, mut picks) = (0, [0; 2]);
    let (mut low, mut high) = (0, 0);
    let mut state = 0;
    for row in merged.lines() {
        let marker =
            row.as_bytes().first().copied().filter(|m| {
                b"<|=>".contains(m) && row.bytes().take_while(|b| b == m).count() == width
            });
        match (state, marker) {
            (0, Some(b'<')) => (state, picks) = (1, [0; 2]),
            (1, Some(b'|')) => state = 2,
            (1 | 2, Some(b'=')) => state = 3,
            (3, Some(b'>')) => {
                state = 0;
                low += picks[0].min(picks[1]);
                high += picks[0].max(picks[1]);
            }
            _ if row.trim() != line => {}
            _ => match state {
                0 => outside += 1,
                1 => picks[0] += 1,
                3 => picks[1] += 1,
                _ => {}
            },
        }
    }
    [outside + low, outside + high]
}

/// Whether both sides removed a comment between base's definitions (or above
/// one that both still have), and one of them put a definition it added in the
/// comment's place, with a comment of its own on top. That comment may be the
/// old one reworded, which the other side deleted or reworded too. The units
/// can't tell: it came with the added definition. So this is a doubt, for
/// git's line merge to decide.
/// `loose` is base as the plain parse has it, `units` are as in [`miscounted`].
pub(super) fn reworded_above_added(
    lang: Language,
    changes: &[EntityChange],
    loose: &[Entity],
    units: [&[Entity]; 3],
    src: Sources,
) -> bool {
    // A comment line is noted as its entity's start and its number in there.
    fn text<'a>(src: &'a str, e: &Entity) -> &'a str {
        src.get(e.span.clone()).unwrap_or("")
    }
    // On each side, the comment lines on top of the definitions it added.
    let sides = [(src.ours, units[1]), (src.theirs, units[2])];
    let mut tops = [Vec::new(), Vec::new()];
    for c in changes.iter().filter(|c| c.base.is_none()) {
        let (side, i) = match (c.ours.index, c.theirs.index) {
            (Some(i), None) => (0, i),
            (None, Some(i)) => (1, i),
            _ => continue,
        };
        let (file, entities) = sides[side];
        if let Some(e) = entities.get(i) {
            let above = comments_above(lang, text(file, e));
            tops[side].extend(above.into_iter().map(|(n, _)| (e.span.start, n)));
        }
    }
    if tops.iter().all(Vec::is_empty) {
        return false;
    }
    // Base's comment lines between definitions, and those on top of one that
    // both sides still have.
    let mut comments = Vec::new();
    for e in loose.iter().filter(|e| e.kind == EntityKind::Interstitial) {
        let found =
            lines(lang, text(src.base, e)).filter(|(_, l, comment)| *comment && has_word(l));
        comments.extend(found.map(|(n, l, _)| (e.span.start, n, l)));
    }
    for c in changes {
        let kept = c.ours.index.is_some() && c.theirs.index.is_some();
        if let Some(e) = c.base.filter(|_| kept).and_then(|i| units[0].get(i)) {
            let found = comments_above(lang, text(src.base, e));
            comments.extend(found.into_iter().map(|(n, l)| (e.span.start, n, l)));
        }
    }
    // Those that are gone, or rarer, on both sides.
    let mut counts: HashMap<&str, [usize; 3]> =
        comments.iter().map(|&(.., l)| (l, [0; 3])).collect();
    for (i, file) in [src.base, src.ours, src.theirs].into_iter().enumerate() {
        for line in file.lines() {
            if let Some(c) = counts.get_mut(line.trim()) {
                c[i] += 1;
            }
        }
    }
    comments.retain(|(.., l)| counts.get(l).is_some_and(|[b, o, t]| o < b && t < b));
    if comments.is_empty() {
        return false;
    }
    let line = |file: &str, start: usize, n: usize| file[..start].matches('\n').count() + n;
    let gone: Vec<usize> = comments
        .iter()
        .map(|&(start, n, _)| line(src.base, start, n))
        .collect();
    sides.iter().zip(&tops).any(|(&(file, _), top)| {
        let top: Vec<usize> = top.iter().map(|&(start, n)| line(file, start, n)).collect();
        !top.is_empty()
            && diff_ranges(src.base, file, DiffAlgorithm::Myers)
                .iter()
                .any(|(old, new)| {
                    gone.iter().any(|n| old.contains(n)) && top.iter().any(|n| new.contains(n))
                })
    })
}

/// The trimmed lines of the comments that `unit` starts with, up to its first
/// line of code other than decorators, annotations and attributes: a comment
/// can stand below `#[test]` too. One inside such an attribute, or after the
/// definition it shares its line with, doesn't count. A line without a letter
/// or digit is no code (the closer of the class before it, which its unit can
/// start with), and no comment either (`/**`, `*/`).
fn lines_above(lang: Language, unit: &str) -> Vec<&str> {
    let above = comments_above(lang, unit);
    above.into_iter().map(|(_, line)| line).collect()
}

/// [`lines_above`], each with its line number in `unit`.
fn comments_above(lang: Language, unit: &str) -> Vec<(usize, &str)> {
    let mut above = Vec::new();
    // The attribute being read, and whether there was one.
    let mut open: Option<Scan> = None;
    let mut attribute = false;
    for (n, line, comment) in lines(lang, unit) {
        let starts = !comment && starts_one(line, lang);
        if open.is_some() || starts {
            attribute = true;
            let mut scan = open
                .take()
                .unwrap_or_else(|| Scan::new(lang == Language::Python));
            if scan.line(line).is_none() {
                break;
            }
            open = (!scan.closed()).then_some(scan);
        } else if comment {
            above.extend(has_word(line).then_some((n, line)));
        } else if has_word(line) || attribute && line.starts_with('{') {
            // The body of `#[test] fn f()` can start on a line of its own.
            break;
        }
    }
    above
}

fn has_word(line: &str) -> bool {
    line.contains(char::is_alphanumeric)
}

/// The trimmed lines of `text`, numbered, and whether each is (in) a comment.
fn lines(lang: Language, text: &str) -> impl Iterator<Item = (usize, &str, bool)> {
    let hash = lang == Language::Python;
    let mut in_block = false;
    text.lines()
        .map(str::trim)
        .enumerate()
        .map(move |(n, line)| {
            let block = in_block || !hash && line.starts_with("/*");
            if block {
                in_block = !line.contains("*/");
            }
            let comment = block || line.starts_with(if hash { "#" } else { "//" });
            (n, line, comment)
        })
}
