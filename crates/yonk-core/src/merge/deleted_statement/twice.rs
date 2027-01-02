//! A statement or member that both sides moved, each to another place.
//!
//! ```python
//! assert k == 1       # ours moves this line below `run()`,
//! run()
//! go()                # theirs moves it down here
//! last()
//! ```
//!
//! Git's line merge takes both new places for additions, and is clean with the
//! line in both. No side deleted it, so the other rules here see nothing. Nor
//! do they when base has the statement several times, and a side moved or
//! deleted one of the copies.
//!
//! Counting tells. Where no side has a statement more often than base, nobody
//! added one, and a right merge has it at most as often as the side with the
//! fewest. More is right only when both sides took out the same copy and each
//! put an equal one elsewhere for a reason of its own. That can't be told from
//! a move, and a conflict is a fair answer to it.

use std::collections::HashMap;
use std::hash::Hash;

use super::Sources;

/// The lines that both sides took out of the same place. Without one no
/// statement can be there too often, and most merges have none: only the
/// others are worth a look at the statements, and a parse of the result.
pub(super) struct Lines<'s>(Vec<&'s str>);

impl<'s> Lines<'s> {
    /// A 3-way merge has a line as often as ours and theirs together, less
    /// base, and once more for each copy that both sides took out.
    pub(super) fn new(src: Sources<'s>, merged: &'s str) -> Self {
        let mut more: HashMap<&str, isize> = HashMap::with_capacity(src.base.len() / 32);
        for (text, n) in [(src.base, 1), (src.ours, -1), (src.theirs, -1), (merged, 1)] {
            for line in text.lines() {
                *more.entry(line.trim()).or_default() += n;
            }
        }
        more.retain(|line, n| *n > 0 && !line.is_empty());
        Self(more.into_keys().collect())
    }

    pub(super) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Whether one of the lines has the first line of `statement`.
    pub(super) fn has(&self, statement: &str) -> bool {
        let first = statement.lines().next().unwrap_or("").trim();
        self.0.iter().any(|line| line.contains(first))
    }
}

/// How often the result may have each statement of base that no side has more
/// often than base. `versions` are base, ours and theirs.
pub(super) fn most<K: Hash + Eq>(versions: [&HashMap<K, usize>; 3]) -> HashMap<&K, usize> {
    let [was, ours, theirs] = versions;
    was.iter()
        .filter_map(|(key, n)| {
            let [ours, theirs] = [ours, theirs].map(|m| m.get(key).copied().unwrap_or(0));
            (ours.max(theirs) <= *n).then(|| (key, ours.min(theirs)))
        })
        .collect()
}

/// Whether the `result` has a statement more often than `most` allows.
pub(super) fn exceeds<K: Hash + Eq>(result: &HashMap<K, usize>, most: &HashMap<&K, usize>) -> bool {
    most.iter()
        .any(|(key, most)| result.get(*key).is_some_and(|n| n > most))
}
