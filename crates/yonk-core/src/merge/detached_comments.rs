//! A comment right above a definition that one side cut off from it, by
//! putting code between the two.
//!
//! The comment is part of the definition's unit in base, and of another unit
//! (the added code, or what is before it) on that side. To the unit merge that
//! reads as "deleted here, added there", so it doesn't see that the other side
//! deleted or reworded the very same comment, or cut it off as well: the
//! comment then comes back, or is there twice. The lines between definitions
//! can't show it either, as base has no such line there. [`miscounted`] counts
//! the comment's lines in the whole files instead.
//!
//! A comment between definitions can get lost the same way: one side deletes
//! it, the other rewords it and adds a definition right below, which takes the
//! comment into its unit. [`reworded_above_added`] looks for that.

use crate::line::{diff_ranges, DiffAlgorithm};
use crate::matching::{EntityChange, Sources};
use crate::{Entity, EntityKind, Language};
use std::collections::HashMap;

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
    let files = [src.base, src.ours, src.theirs];
    let unit = |version: usize, i: Option<usize>| {
        let span = units[version].get(i?)?.span.clone();
        files[version].get(span)
    };
    // Lines already counted: the same one can stand above many definitions.
    let mut counted = HashMap::new();
    changes.iter().any(|c| {
        let Some(was) = unit(0, c.base) else {
            return false;
        };
        let now = [unit(1, c.ours.index), unit(2, c.theirs.index)].map(|t| t.unwrap_or(""));
        if now == [was; 2] {
            return false;
        }
        let above = lines_above(lang, was);
        if above.is_empty() {
            return false;
        }
        let now = now.map(|t| lines_above(lang, t));
        above.iter().any(|line| {
            let times = |v: &[&str]| v.iter().filter(|l| *l == line).count();
            let gone = now.each_ref().map(|v| times(v) < times(&above));
            if gone == [false; 2] {
                return false;
            }
            let count = |text: &str| text.lines().filter(|l| l.trim() == *line).count();
            let [b, o, t, n] = *counted
                .entry(*line)
                .or_insert_with(|| [src.base, src.ours, src.theirs, merged].map(count));
            // Gone from above the definition, but not from the file.
            (gone[0] && o >= b || gone[1] && t >= b) && (o == b && n != t || t == b && n != o)
        })
    })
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
/// line of code. A line without a letter or digit is no code (the closer of
/// the class before it, which its unit can start with), and no comment either
/// (`/**`, `*/`).
fn lines_above(lang: Language, unit: &str) -> Vec<&str> {
    let above = comments_above(lang, unit);
    above.into_iter().map(|(_, line)| line).collect()
}

/// [`lines_above`], each with its line number in `unit`.
fn comments_above(lang: Language, unit: &str) -> Vec<(usize, &str)> {
    lines(lang, unit)
        .take_while(|(_, line, comment)| *comment || !has_word(line))
        .filter(|(_, line, _)| has_word(line))
        .map(|(n, line, _)| (n, line))
        .collect()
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
