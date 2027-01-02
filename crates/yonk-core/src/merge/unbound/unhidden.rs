//! Reads that one side uncovered: a line both versions have reads a
//! parameter or local in base, and a top-level name (an import) in the side,
//! which took that parameter or local away. No line diff shows such a read as
//! new, but it is the side's code as much as a line it added.

use super::reads;
use crate::parse::Parsed;
use crate::{EntityKind, Language};
use std::collections::{HashMap, HashSet};

/// Whether some definition of the side reads the top-level name `name` on a
/// line of its text more often than base's definition of that name does.
/// `files` and `parsed` are base and the side. Code between definitions is
/// taken together, since it has no name to go by.
///
/// A line that only got another layout is base's line: `kept` gives the place
/// in base of a byte of the side on such a line. If the same
/// definition of base reads the top-level name there, nothing was uncovered.
pub(crate) fn uncovered(
    lang: Language,
    files: [&str; 2],
    parsed: [&Parsed; 2],
    name: &str,
    kept: impl Fn(usize) -> Option<usize>,
) -> bool {
    let [base, side] = files;
    let [in_base, in_side] = parsed;
    let new = reads_by_line(lang, side, in_side, name);
    if new.is_empty() {
        return false;
    }
    let old = reads_by_line(lang, base, in_base, name);
    new.iter()
        .filter(|(at, reads)| old.get(at).map_or(true, |o| reads.len() > o.len()))
        .any(|(&(kind, owner, _), reads)| {
            // Base's reads in the same definition.
            let were: HashSet<usize> = old
                .iter()
                .filter(|(at, _)| (at.0, at.1) == (kind, owner))
                .flat_map(|(_, reads)| reads.iter().copied())
                .collect();
            let read_before = |at| kept(at).is_some_and(|was| were.contains(&was));
            !reads.iter().all(|&at| read_before(at))
        })
}

/// A definition's kind and name, and a line in it.
type Place<'a> = (EntityKind, &'a str, &'a str);

/// Where `src` reads the top-level name `name`, by place.
fn reads_by_line<'a>(
    lang: Language,
    src: &'a str,
    parsed: &'a Parsed,
    name: &str,
) -> HashMap<Place<'a>, Vec<usize>> {
    let mut places: HashMap<Place, Vec<usize>> = HashMap::new();
    for at in reads::top_level(lang, src, parsed, name) {
        let Some(e) = parsed.entities.iter().find(|e| e.span.contains(&at)) else {
            continue;
        };
        let owner = match e.kind {
            EntityKind::Interstitial => "",
            _ => e.name.as_str(),
        };
        let start = src[..at].rfind('\n').map_or(0, |i| i + 1);
        let line = src[start..].lines().next().unwrap_or_default();
        places.entry((e.kind, owner, line)).or_default().push(at);
    }
    places
}
