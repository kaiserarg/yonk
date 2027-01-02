//! Indented code that one side added and that a clean merge wrote between
//! other kept lines than on that side: a member of a class, or a statement in
//! a block.
//!
//! ```py
//! class Worker:
//!     state = None        # ours deletes this line, and adds
//!     pool = None         # a property `state` at the end;
//!                         # theirs adds `pool`
//!     def start(self): ...
//! ```
//!
//! The property can pair with the deleted line, and then takes `pool`, which
//! stands after it, to the end of the class.
//!
//! The same line is often in many definitions, so a line counts together with
//! the lines it is nested in, by indentation, and is compared with the other
//! lines directly in the same block only.

use super::{drop_moved, Place, Places, COMMON};
use crate::matching::Sources;
use crate::parse::Parsed;
use crate::EntityKind;
use std::collections::HashMap;

/// A line in the block that `parent` opens.
struct Line {
    parent: usize,
    telling: bool,
    places: Places,
}

/// The lines of the four texts, each one after the line it is nested in. The
/// first stands for the file.
fn lines(src: Sources, parses: [&Parsed; 3], merged: &str) -> Vec<Line> {
    let mut lines = vec![Line {
        parent: 0,
        telling: false,
        places: [Place::At(0); 4],
    }];
    let mut ids: HashMap<(usize, &str), usize> = HashMap::new();
    let texts = [src.base, src.ours, src.theirs, merged];
    for (v, text) in texts.into_iter().enumerate() {
        let mut imports = parses
            .get(v)
            .into_iter()
            .flat_map(|p| &p.entities)
            .filter(|e| e.kind == EntityKind::Import)
            .map(|e| e.span.clone())
            .peekable();
        // The lines that the next one can be nested in, with their indents.
        let mut open: Vec<(usize, usize)> = Vec::new();
        let mut start = 0;
        for whole in text.split_inclusive('\n') {
            let end = start + whole.len();
            while imports.next_if(|i| i.end <= start).is_some() {}
            let import = imports.peek().is_some_and(|i| i.start < end);
            let at = std::mem::replace(&mut start, end);
            let line = whole.trim();
            if line.is_empty() {
                continue;
            }
            let indent = whole.len() - whole.trim_start().len();
            while open.last().is_some_and(|&(i, _)| i >= indent) {
                open.pop();
            }
            let parent = open.last().map_or(0, |&(_, id)| id);
            let id = *ids.entry((parent, line)).or_insert(lines.len());
            if id == lines.len() {
                lines.push(Line {
                    parent,
                    telling: telling(line),
                    places: Places::default(),
                });
            }
            open.push((indent, id));
            if let Some(line) = lines.get_mut(id) {
                let place = &mut line.places[v];
                *place = match *place {
                    Place::Nowhere if !import => Place::At(at),
                    _ => Place::Unclear,
                };
            }
        }
    }
    lines
}

/// Whether a line can be told from the other lines of its block.
fn telling(line: &str) -> bool {
    line.split(|c: char| !c.is_alphanumeric() && c != '_')
        .any(|word| !word.is_empty() && !COMMON.contains(&word))
}

/// Whether an indented line that one side added stands in `merged` between
/// other kept lines of its block than on that side. As at top level, a kept
/// line is one that no side moved past another.
pub(super) fn changed_places(src: Sources, parses: [&Parsed; 3], merged: &str) -> bool {
    let lines = lines(src, parses, merged);
    // Blocks that all four texts have once, themselves in such a block.
    let mut clear = vec![true; lines.len()];
    for (id, line) in lines.iter().enumerate().skip(1) {
        clear[id] = clear[line.parent] && line.places.iter().all(|p| p.line().is_some());
    }
    let mut blocks: HashMap<usize, Vec<&Places>> = HashMap::new();
    for line in lines.iter().filter(|l| l.parent != 0 && l.telling) {
        if clear[line.parent] {
            blocks.entry(line.parent).or_default().push(&line.places);
        }
    }
    blocks.values().any(|block| changed(block))
}

/// Whether a line of a block that one side added changed places.
fn changed(block: &[&Places]) -> bool {
    let added = |p: &Places, side: usize| {
        p[0] == Place::Nowhere && p[3 - side] == Place::Nowhere && p[side].line().is_some()
    };
    if !block.iter().any(|p| added(p, 1) || added(p, 2)) {
        return false;
    }
    let mut kept: Vec<[usize; 4]> = block
        .iter()
        .filter_map(|p| {
            let [b, o, t, m] = p.map(Place::line);
            Some([b?, o?, t?, m?])
        })
        .collect();
    kept.sort_unstable();
    for side in [1, 2] {
        drop_moved(&mut kept, side);
    }
    // How many kept lines are before a line in base, ours, theirs or the merge.
    let order = [0, 1, 2, 3].map(|v| {
        let mut places: Vec<usize> = kept.iter().map(|k| k[v]).collect();
        places.sort_unstable();
        places
    });
    let before = |v: usize, line: usize| order[v].partition_point(|&k| k < line);
    // A new line can go where another line went: as the edit of one that the
    // other side moved, or beside one that both added, each at its own place,
    // and that the merge has once.
    let followed = |side: usize, from: usize, to: usize| {
        block.iter().any(|p| {
            let old = match (p[0], p[side]) {
                (Place::At(old), Place::Nowhere) => before(0, old),
                (Place::Nowhere, Place::At(new)) => before(side, new),
                _ => return false,
            };
            let other = p[3 - side].line().map(|at| before(3 - side, at));
            old == from && other == Some(to)
        })
    };
    [1, 2].into_iter().any(|side| {
        block
            .iter()
            .filter(|p| added(p, side))
            .filter_map(|p| Some((before(side, p[side].line()?), before(3, p[3].line()?))))
            .any(|(there, here)| there != here && !followed(side, there, here))
    })
}
