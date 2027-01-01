//! Top-level code that one side added and that a clean unit merge wrote on the
//! wrong side of code both sides keep.
//!
//! Loose code (statements between definitions) is part of the unit of the
//! definition before it. A definition that one side adds between the two
//! takes the loose code into its own unit, so the units say that the loose
//! code left the old definition and is new after the added one. What the
//! other side adds after that loose code stands, by the units, right after
//! the old definition: before the loose code if it is written first. Every
//! line is there once, so nothing that counts lines can tell.

use crate::matching::Sources;
use crate::parse::Parsed;
use crate::EntityKind;
use std::collections::HashMap;

/// Where a line stands in base, ours, theirs and the merge, by line number.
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

/// Whether a top-level line that one side added stands in `merged` between
/// other kept lines than on that side. A kept line is one that all four texts
/// hold once and that neither side moved past another such line. Import lines
/// are left out, as imports merge as a set.
pub(super) fn changed_places(src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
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
        for (n, whole) in text.split_inclusive('\n').enumerate() {
            let end = start + whole.len();
            while imports.next_if(|i| i.end <= start).is_some() {}
            let import = imports.peek().is_some_and(|i| i.start < end);
            start = end;
            let line = whole.trim_end();
            if !telling(line) {
                continue;
            }
            let place = &mut lines.entry(line).or_default()[v];
            *place = match *place {
                Place::Nowhere if !import => Place::At(n),
                _ => Place::Unclear,
            };
        }
    }
    let added = |p: &Places, side: usize| {
        p[0] == Place::Nowhere && p[3 - side] == Place::Nowhere && p[side].line().is_some()
    };
    // With one side's additions only, nothing can come between.
    if ![1, 2].iter().all(|&s| lines.values().any(|p| added(p, s))) {
        return false;
    }
    let mut kept: Vec<[usize; 4]> = lines
        .values()
        .filter_map(|p| {
            let [b, o, t, m] = p.map(Place::line);
            Some([b?, o?, t?, m?])
        })
        .collect();
    kept.sort_unstable();
    for side in [1, 2] {
        drop_moved(&mut kept, side);
    }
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
