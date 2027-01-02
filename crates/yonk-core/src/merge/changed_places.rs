//! Top-level code that one side added and that a clean unit merge wrote on the
//! wrong side of code both sides keep.
//!
//! Loose code (statements between definitions) is part of the unit of the
//! definition before it. A definition that one side adds between the two
//! takes the loose code into its own unit, so the units say that the loose
//! code left the old definition and is new after the added one. What the
//! other side adds after that loose code stands, by the units, right after
//! the old definition: before the loose code if it is written first. The same
//! happens where the other side only deletes the definition beside the added
//! code. Every line is there once, so nothing that counts lines can tell.
//!
//! A definition that one side renamed or edited has a new line too, but it is
//! no addition: it stands where the other side has the old one, which may
//! have moved. It is kept code as well. With `K = f()` renamed to `J = f()` by
//! the side that also adds code below it, the units say that `J` is new and
//! `K` is deleted, and what the other side adds above `K` has nothing else to
//! stand before.
//!
//! [`indented`] looks at the code in classes and other blocks.

mod indented;

use super::{replace_word, short_name};
use crate::matching::{EntityChange, Sources};
use crate::parse::Parsed;
use crate::{Entity, EntityKind};
use std::collections::HashMap;
use std::ops::Range;

/// Where a line stands in base, ours, theirs and the merge: the byte it
/// starts at.
type Places = [Place; 4];

#[derive(Clone, Copy, Default, PartialEq)]
enum Place {
    #[default]
    Nowhere,
    At(usize),
    /// More than once, or in an import: it says nothing about order.
    Unclear,
}

impl Place {
    fn line(self) -> Option<usize> {
        match self {
            Place::At(n) => Some(n),
            _ => None,
        }
    }
}

/// Words that make up a line in any block: one side's new `} else {` is not
/// the one that the other side deleted.
const COMMON: &[&str] = &[
    "break", "continue", "default", "do", "else", "finally", "loop", "pass", "return", "try",
];

/// Whether a line is at top level, so not indented, and can be told from the
/// lines of other code. Inside a definition the same line is often in another
/// one too, and code moves between the two.
fn telling(line: &str) -> bool {
    !line.starts_with(char::is_whitespace)
        && line
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| !word.is_empty() && !COMMON.contains(&word))
}

/// The units of the three versions and how they pair up.
struct Units<'a> {
    texts: [&'a str; 3],
    changes: &'a [EntityChange],
    units: [&'a [Entity]; 3],
    cores: &'a [Vec<Range<usize>>; 3],
}

impl<'a> Units<'a> {
    /// The unit that `c` has in version `v`.
    fn index(c: &EntityChange, v: usize) -> Option<usize> {
        [c.base, c.ours.index, c.theirs.index][v]
    }

    /// Where the code of a definition (or constant, or statement with a unit
    /// of its own) is: from the start of its first line, without the loose
    /// code in its unit.
    fn code(&self, v: usize, i: usize) -> Option<Range<usize>> {
        let unit = self.units[v].get(i)?;
        let first = self.cores[v].partition_point(|r| r.start < unit.span.start);
        let core = self.cores[v].get(first)?;
        let own = unit.kind != EntityKind::Interstitial && core.start < unit.span.end;
        let before = self.texts[v].get(..core.start)?;
        let start = before.rfind('\n').map_or(0, |n| n + 1);
        own.then(|| start..core.end.min(unit.span.end))
    }

    /// The code of every definition that all three versions hold on ours and
    /// theirs, in order. A new line there is an edit or a rename.
    fn paired(&self) -> [Vec<Range<usize>>; 2] {
        [1, 2].map(|v| {
            let all = |c: &&EntityChange| (0..3).all(|v| Self::index(c, v).is_some());
            let mut codes: Vec<_> = self
                .changes
                .iter()
                .filter(all)
                .filter_map(|c| self.code(v, Self::index(c, v)?))
                .collect();
            codes.sort_unstable_by_key(|r| r.start);
            codes
        })
    }

    /// The line of a definition that has its name.
    fn head(&self, v: usize, i: usize) -> Option<&'a str> {
        let name = short_name(&self.units[v].get(i)?.name);
        let mut lines = self.texts[v].get(self.code(v, i)?)?.lines();
        lines
            .find(|l| replace_word(l, name) != **l)
            .map(str::trim_end)
    }

    /// The definitions of base that `side` renamed and didn't edit otherwise,
    /// where the matcher didn't pair the two, each with its unit on `side`. Of
    /// definitions that differ only in their names, no telling which became
    /// which: left out.
    fn renamed(&self, side: usize) -> HashMap<usize, usize> {
        let only_in = |v: usize, other: usize| {
            let mut found: HashMap<(EntityKind, String), Option<usize>> = HashMap::new();
            for c in self.changes {
                let (Some(i), None) = (Self::index(c, v), Self::index(c, other)) else {
                    continue;
                };
                let Some(code) = self.code(v, i).and_then(|r| self.texts[v].get(r)) else {
                    continue;
                };
                let unit = &self.units[v][i];
                if unit.kind == EntityKind::Import {
                    continue;
                }
                found
                    .entry((
                        unit.kind,
                        replace_word(code.trim_end(), short_name(&unit.name)),
                    ))
                    .and_modify(|twice| *twice = None)
                    .or_insert(Some(i));
            }
            found
        };
        let old = only_in(0, side);
        if old.is_empty() {
            return HashMap::new();
        }
        let new = only_in(side, 0);
        old.iter()
            .filter_map(|(code, old)| Some(((*old)?, (*new.get(code)?)?)))
            .collect()
    }

    /// The lines with the names of the definitions whose line a side changed,
    /// in base, ours, theirs and, as they have to be, the merge.
    fn changed_heads(&self) -> Vec<[&'a str; 4]> {
        let renamed = [1, 2].map(|side| self.renamed(side));
        let heads = self.changes.iter().filter_map(|c| {
            let i = c.base?;
            let on = |v: usize| {
                let paired = Self::index(c, v);
                self.head(v, paired.or_else(|| renamed[v - 1].get(&i).copied())?)
            };
            let (base, ours, theirs) = (self.head(0, i)?, on(1)?, on(2)?);
            let merged = if ours == base { theirs } else { ours };
            let one = theirs == base || theirs == merged;
            (one && merged != base).then_some([base, ours, theirs, merged])
        });
        heads.collect()
    }
}

/// Whether a line that one side added, at top level or [in a block](indented),
/// stands in `merged` between other kept lines than on that side. A kept line is one that all four texts
/// hold once, or the line of a definition that a side renamed or edited, and
/// that neither side moved past another such line. Import lines are left out,
/// as imports merge as a set, and the changed lines of definitions that all
/// three versions hold are no additions (see [`Units::paired`]). `cores` are the
/// spans of the code in `units`, without what is folded into them.
pub(super) fn changed_places(
    src: Sources,
    parses: [&Parsed; 3],
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    cores: &[Vec<Range<usize>>; 3],
    merged: &str,
) -> bool {
    at_top_level(src, parses, changes, units, cores, merged)
        || indented::changed_places(src, parses, merged)
}

/// [`changed_places`] for the lines that are not indented.
fn at_top_level(
    src: Sources,
    parses: [&Parsed; 3],
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    cores: &[Vec<Range<usize>>; 3],
    merged: &str,
) -> bool {
    let mut lines: HashMap<&str, Places> = HashMap::new();
    let texts = [src.base, src.ours, src.theirs, merged];
    for (v, text) in texts.into_iter().enumerate() {
        let mut imports = parses
            .get(v)
            .into_iter()
            .flat_map(|p| &p.entities)
            .filter(|e| e.kind == EntityKind::Import)
            .map(|e| e.span.clone())
            .peekable();
        let mut start = 0;
        for whole in text.split_inclusive('\n') {
            let end = start + whole.len();
            while imports.next_if(|i| i.end <= start).is_some() {}
            let import = imports.peek().is_some_and(|i| i.start < end);
            let at = std::mem::replace(&mut start, end);
            let line = whole.trim_end();
            if !telling(line) {
                continue;
            }
            let place = &mut lines.entry(line).or_default()[v];
            *place = match *place {
                Place::Nowhere if !import => Place::At(at),
                _ => Place::Unclear,
            };
        }
    }
    let units = Units {
        texts: [src.base, src.ours, src.theirs],
        changes,
        units,
        cores,
    };
    let paired = units.paired();
    let added = |p: &Places, side: usize| {
        let new = p[0] == Place::Nowhere && p[3 - side] == Place::Nowhere;
        new && p[side].line().is_some_and(|at| {
            let codes = &paired[side - 1];
            let next = codes.partition_point(|r| r.start <= at);
            next == 0 || codes[next - 1].end <= at
        })
    };
    if ![1, 2].iter().any(|&s| lines.values().any(|p| added(p, s))) {
        return false;
    }
    let mut kept: Vec<[usize; 4]> = lines
        .values()
        .filter_map(|p| {
            let [b, o, t, m] = p.map(Place::line);
            Some([b?, o?, t?, m?])
        })
        .collect();
    // A changed line counts when no side moved it past any other line. It must
    // not take an unchanged one out of the count, so those are asked alone too.
    let mut all = kept.clone();
    all.extend(units.changed_heads().into_iter().filter_map(|heads| {
        let at = |v: usize| lines.get(heads[v])?[v].line();
        Some([at(0)?, at(1)?, at(2)?, at(3)?])
    }));
    for kept in [&mut kept, &mut all] {
        kept.sort_unstable();
        for side in [1, 2] {
            drop_moved(kept, side);
        }
    }
    kept.extend(all);
    kept.sort_unstable();
    kept.dedup();
    // The kept lines' places in each text, in order: how many are before a
    // line is then a binary search away.
    let order = [1, 2, 3].map(|v| {
        let mut places: Vec<usize> = kept.iter().map(|k| k[v]).collect();
        places.sort_unstable();
        places
    });
    let before = |v: usize, line: usize| order[v - 1].partition_point(|&k| k < line);
    [1, 2].into_iter().any(|side| {
        lines
            .values()
            .filter(|p| added(p, side))
            .filter_map(|p| Some((p[side].line()?, p[3].line()?)))
            .any(|(there, here)| before(side, there) != before(3, here))
    })
}

/// Leave out every line that `side` has on another side of some other line
/// than base does. `kept` is in base's order.
fn drop_moved(kept: &mut Vec<[usize; 4]>, side: usize) {
    let mut stays = vec![true; kept.len()];
    let mut last = 0;
    for (k, stays) in kept.iter().zip(&mut stays) {
        *stays = k[side] >= last;
        last = last.max(k[side]);
    }
    let mut first = usize::MAX;
    for (k, stays) in kept.iter().zip(&mut stays).rev() {
        *stays &= k[side] <= first;
        first = first.min(k[side]);
    }
    let mut stays = stays.into_iter();
    kept.retain(|_| stays.next().unwrap_or(false));
}
