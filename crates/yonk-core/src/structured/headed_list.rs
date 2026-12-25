//! Headed text lists: `*.txt` files that hold lists under headings.
//!
//! A version is cut into blocks. A block starts at the first line, or at a
//! `#` line after a blank one; its leading `#` lines are its heading, which
//! names it. A paragraph without a heading belongs to the block above it.
//! A block one side added, removed or changed takes that side. Blocks both
//! sides added at the same place are all kept, ours first.
//!
//! The caller asks only where git's line merge conflicts, and uses the result
//! only when it is clean, so a clean result must be right: no later check
//! looks at it. Whatever is in doubt is [`Structured::Unsupported`], which
//! keeps git's conflict:
//!
//! - text that may be no such list: an entry with a space in it (prose), an
//!   indented line, a control character (CRLF too), no final newline, a blank
//!   first or last line, a heading used twice, or fewer than two blocks in
//!   base that have both a heading and entries;
//! - a section line (`[options]`, `options:`): it decides what every later
//!   line means, across blank lines and headings, so a block put after it
//!   could change its meaning;
//! - base blocks in another order, or one both sides changed differently (one
//!   may have removed it);
//! - an added block without a heading, or one heading added by both sides with
//!   different entries or at different places;
//! - an entry or comment line one side added that the other side added or
//!   removed elsewhere, entries compared by [`text_list_key`];
//! - an entry base lists under two headings when each side removed another
//!   copy: the merge would drop it completely;
//! - an added block that may have lost its place or its parent: the other side
//!   removed the block just before it or any block that is only a heading, or
//!   added blocks there that are only a heading or of another heading level;
//! - any block that would come to stand under other parent headings (by the
//!   number of `#`) than its author gave it, because the other side added,
//!   removed or renamed a parent;
//! - a block both sides removed when either also added one: they may have
//!   renamed it in two ways.

use super::line_set::text_list_key;
use super::Structured;
use std::collections::{HashMap, HashSet};

/// Merge three versions of a headed list that git's line merge conflicts on:
/// [`Structured::Clean`] or [`Structured::Unsupported`]; see the module docs.
pub(super) fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    blocks_merge(base, ours, theirs).map_or(Structured::Unsupported, Structured::Clean)
}

#[derive(Debug, PartialEq, Eq)]
struct Block<'a> {
    /// Blank lines before it.
    blank: usize,
    /// How many of `lines` are its heading: the leading `#` lines.
    heading: usize,
    /// Its lines, inner blank ones included.
    lines: Vec<&'a str>,
}

impl<'a> Block<'a> {
    fn heading(&self) -> &[&'a str] {
        self.lines.get(..self.heading).unwrap_or_default()
    }

    fn heading_only(&self) -> bool {
        self.heading == self.lines.len()
    }

    /// How many `#` its first line starts with.
    fn level(&self) -> usize {
        let first = self.lines.first().copied().unwrap_or_default();
        first.len() - first.trim_start_matches('#').len()
    }
}

/// The blocks of one version, or `None` when it may be no headed list.
fn parse(text: &str) -> Option<Vec<Block<'_>>> {
    let mut blocks: Vec<Block> = Vec::new();
    let mut blank = 0;
    for line in text.strip_suffix('\n')?.split('\n') {
        if line.is_empty() {
            if blocks.is_empty() {
                return None;
            }
            blank += 1;
            continue;
        }
        let comment = line.starts_with('#');
        let marker = ["<<<<<<<", "=======", ">>>>>>>", "|||||||"];
        if line.trim() != line
            || line.contains(char::is_control)
            || line.starts_with('!')
            || line.starts_with("//")
            || marker.iter().any(|m| line.starts_with(m))
            || (!comment && line.contains(char::is_whitespace))
            // A section line, whose reach blocks don't show.
            || line.starts_with('[')
            || (!comment && line.ends_with(':'))
        {
            return None;
        }
        match blocks.last_mut() {
            Some(block) if blank == 0 || !comment => {
                block.lines.resize(block.lines.len() + blank, "");
                if comment && block.heading_only() {
                    block.heading += 1;
                }
                block.lines.push(line);
            }
            _ => blocks.push(Block {
                blank,
                heading: usize::from(comment),
                lines: vec![line],
            }),
        }
        blank = 0;
    }
    let mut seen = HashSet::new();
    let unique = blocks.iter().all(|b| seen.insert(b.heading()));
    (blank == 0 && !blocks.is_empty() && unique).then_some(blocks)
}

/// One side, seen from base.
struct Side<'b, 'a> {
    /// Its version of each base block, `None` where it removed it.
    kept: Vec<Option<&'b Block<'a>>>,
    /// Its new blocks after base block `g - 1` and before base block `g`.
    added: Vec<Vec<&'b Block<'a>>>,
}

impl<'b, 'a> Side<'b, 'a> {
    /// `None` when base blocks changed their order or a new block has no
    /// heading.
    fn new(places: &HashMap<&[&str], usize>, blocks: &'b [Block<'a>]) -> Option<Side<'b, 'a>> {
        let mut kept = vec![None; places.len()];
        let mut added = vec![Vec::new(); places.len() + 1];
        let mut gap = 0;
        for block in blocks {
            match places.get(block.heading()) {
                Some(&i) if i < gap => return None,
                Some(&i) => {
                    *kept.get_mut(i)? = Some(block);
                    gap = i + 1;
                }
                None if block.heading == 0 => return None,
                None => added.get_mut(gap)?.push(block),
            }
        }
        Some(Side { kept, added })
    }
}

fn blocks_merge(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let versions = [parse(base)?, parse(ours)?, parse(theirs)?];
    let [base, ours, theirs] = &versions;
    let listed = |b: &&Block| b.heading > 0 && !b.heading_only();
    if base.iter().filter(listed).count() < 2 {
        return None;
    }
    let places: HashMap<&[&str], usize> = base
        .iter()
        .enumerate()
        .map(|(i, b)| (b.heading(), i))
        .collect();
    let sides = [Side::new(&places, ours)?, Side::new(&places, theirs)?];
    if added_unclear(base, &sides) || lines_clash([base, ours, theirs]) {
        return None;
    }

    let [o, t] = &sides;
    let mut merged: Vec<&Block> = Vec::with_capacity(ours.len() + theirs.len());
    for (g, (new_o, new_t)) in o.added.iter().zip(&t.added).enumerate() {
        merged.extend(new_o);
        // The same block added by both is written once.
        merged.extend(new_t.iter().filter(|b| !new_o.contains(b)));
        let Some(b) = base.get(g) else {
            break;
        };
        let (o, t) = (*o.kept.get(g)?, *t.kept.get(g)?);
        merged.extend(if o == t || t == Some(b) {
            o
        } else if o == Some(b) {
            t
        } else {
            return None;
        });
    }

    parents_kept([base, ours, theirs], &merged)?;

    let mut out = String::new();
    for (i, block) in merged.iter().enumerate() {
        let blank = if i == 0 { 0 } else { block.blank.max(1) };
        out.extend(std::iter::repeat('\n').take(blank));
        for line in &block.lines {
            out.push_str(line);
            out.push('\n');
        }
    }
    // The result must read back as these very blocks.
    let read = parse(&out)?;
    read.iter()
        .map(|b| &b.lines)
        .eq(merged.iter().map(|b| &b.lines))
        .then_some(out)
}

type Heading<'b, 'a> = &'b [&'a str];

/// The headings each block stands under, outermost first, by its own heading.
/// A block that is only a heading also holds the blocks of its own level that
/// have entries.
fn parents<'b, 'a: 'b>(
    blocks: impl IntoIterator<Item = &'b Block<'a>>,
) -> HashMap<Heading<'b, 'a>, Vec<Heading<'b, 'a>>> {
    let mut chains = HashMap::new();
    let mut above: Vec<&Block> = Vec::new();
    for block in blocks {
        let level = block.level();
        while above.last().is_some_and(|top| {
            top.level() > level
                || (top.level() == level && (!top.heading_only() || block.heading_only()))
        }) {
            above.pop();
        }
        chains.insert(block.heading(), above.iter().map(|b| b.heading()).collect());
        if block.heading > 0 {
            above.push(block);
        }
    }
    chains
}

/// `None` unless every merged block stands under the headings its author put
/// it under: for a base block the three-way choice, for an added one those of
/// every side that has it.
fn parents_kept(versions: [&[Block]; 3], merged: &[&Block]) -> Option<()> {
    let [base, ours, theirs] = versions.map(parents);
    let result = parents(merged.iter().copied());
    for block in merged {
        let heading = block.heading();
        let (o, t) = (ours.get(heading), theirs.get(heading));
        let want = match base.get(heading) {
            Some(b) => {
                let (o, t) = (o?, t?);
                if o == t || t == b {
                    o
                } else if o == b {
                    t
                } else {
                    return None;
                }
            }
            None if o.is_some() && t.is_some() && o != t => return None,
            None => o.or(t)?,
        };
        if result.get(heading)? != want {
            return None;
        }
    }
    Some(())
}

/// Whether a block a side added may be a rename, or may not belong where the
/// merge would put it.
fn added_unclear(base: &[Block], sides: &[Side; 2]) -> bool {
    let [o, t] = sides;
    // One heading added by both must be one block at one place.
    let mut new_ours = HashMap::new();
    for (g, block) in o
        .added
        .iter()
        .enumerate()
        .flat_map(|(g, l)| l.iter().map(move |b| (g, b)))
    {
        new_ours.insert(block.heading(), (g, block));
    }
    for (g, new) in t.added.iter().enumerate() {
        if new.iter().any(|b| {
            let same = new_ours.get(b.heading());
            same.is_some_and(|&(at, other)| at != g || other != b)
        }) {
            return true;
        }
    }

    // Whether side `s` added a block at `g` that the other side did not.
    let alone = |s: usize, g: usize| {
        let (this, other) = if s == 0 { (o, t) } else { (t, o) };
        let theirs = other.added.get(g);
        this.added
            .get(g)
            .is_some_and(|l| l.iter().any(|b| !theirs.is_some_and(|t| t.contains(b))))
    };
    let gaps = 0..=base.len();
    let any_alone = gaps.clone().any(|g| alone(0, g) || alone(1, g));
    let both_removed = o
        .kept
        .iter()
        .zip(&t.kept)
        .any(|(o, t)| o.is_none() && t.is_none());
    if any_alone && both_removed {
        return true;
    }

    for (s, other) in [(0, t), (1, o)] {
        let Some(this) = sides.get(s) else {
            return true;
        };
        // The other side removed the block an added one follows.
        let before_gone = |g: usize| g > 0 && !matches!(other.kept.get(g - 1), Some(Some(_)));
        if gaps.clone().any(|g| before_gone(g) && alone(s, g)) {
            return true;
        }
        // The other side removed a heading that may stand above an added one.
        let parent_gone = base
            .iter()
            .zip(&other.kept)
            .any(|(b, kept)| b.heading_only() && kept.is_none());
        if parent_gone && this.added.iter().any(|l| !l.is_empty()) {
            return true;
        }
    }

    // Where both sides added blocks, none may end up under another's heading.
    o.added
        .iter()
        .zip(&t.added)
        .enumerate()
        .any(|(g, (new_o, new_t))| {
            let Some(first) = new_o.first() else {
                return false;
            };
            !new_t.is_empty()
                && (alone(0, g) || alone(1, g))
                && new_o
                    .iter()
                    .chain(new_t)
                    .any(|b| b.heading_only() || b.level() != first.level())
        })
}

/// Whether a line only one side added, under its heading, is about the same
/// thing as one the other side added or removed anywhere. A line moved to
/// another heading counts as removed and added. Also whether each side alone
/// removed an entry about the same thing: base had it twice, and none is left.
fn lines_clash(versions: [&[Block]; 3]) -> bool {
    let [base, ours, theirs] = versions.map(|blocks| {
        blocks
            .iter()
            .flat_map(|b| b.lines.iter().map(|l| (b.heading(), *l)))
            .filter(|(_, l)| !l.is_empty())
            .collect::<HashSet<_>>()
    });
    let clash = |this: &HashSet<_>, other: &HashSet<_>| {
        let changed: HashSet<String> = other
            .symmetric_difference(&base)
            .map(|(_, l)| line_key(l))
            .collect();
        this.difference(&base)
            .any(|p| !other.contains(p) && changed.contains(&line_key(p.1)))
    };
    let removed_alone = |this: &HashSet<_>, other: &HashSet<_>| -> HashSet<String> {
        base.difference(this)
            .filter(|p| other.contains(*p) && !p.1.starts_with('#'))
            .map(|(_, l)| line_key(l))
            .collect()
    };
    clash(&ours, &theirs)
        || clash(&theirs, &ours)
        || !removed_alone(&ours, &theirs).is_disjoint(&removed_alone(&theirs, &ours))
}

/// What a line is about: an entry's [`text_list_key`], or a comment's text
/// without its case and closing punctuation.
fn line_key(line: &str) -> String {
    if line.starts_with('#') {
        let text = line.trim_start_matches('#').trim();
        text.trim_end_matches([':', '.', ' ']).to_lowercase()
    } else {
        text_list_key(line)
    }
}
