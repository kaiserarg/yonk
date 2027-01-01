//! Reads that one side uncovered: a line both versions have reads a
//! parameter or local in base, and a top-level name (an import) in the side,
//! which took that parameter or local away. No line diff shows such a read as
//! new, but it is the side's code as much as a line it added.

use super::reads;
use crate::parse::Parsed;
use crate::{EntityKind, Language};
use std::collections::HashMap;

/// Whether some definition of the side reads the top-level name `name` on a
/// line of its text more often than base's definition of that name does.
/// `files` and `parsed` are base and the side. Code between definitions is
/// taken together, since it has no name to go by.
pub(crate) fn uncovered(
    lang: Language,
    files: [&str; 2],
    parsed: [&Parsed; 2],
    name: &str,
) -> bool {
    let [base, side] = files;
    let [in_base, in_side] = parsed;
    let new = reads_by_line(lang, side, in_side, name);
    if new.is_empty() {
        return false;
    }
    let old = reads_by_line(lang, base, in_base, name);
    new.iter()
        .any(|(at, n)| old.get(at).map_or(true, |m| n > m))
}

/// A definition's kind and name, and a line in it.
type Place<'a> = (EntityKind, &'a str, &'a str);

/// How often `src` reads the top-level name `name` at each place.
fn reads_by_line<'a>(
    lang: Language,
    src: &'a str,
    parsed: &'a Parsed,
    name: &str,
) -> HashMap<Place<'a>, usize> {
    let mut places = HashMap::new();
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
        *places.entry((e.kind, owner, line)).or_insert(0) += 1;
    }
    places
}
