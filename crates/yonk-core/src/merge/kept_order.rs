//! Top-level code that all versions have, in an order that no side gave it.
//!
//! Loose code (statements between definitions) is part of a unit: the header,
//! the trailer, or the definition before it. So a block that one side moves
//! past a definition changes units, and the units say that one of them lost it
//! and another got it. When the other side changes those units too, the block
//! can land between code that it stands before or after on both sides. Every
//! line is there once, so nothing that counts lines can tell.

use crate::matching::Sources;
use crate::parse::Parsed;
use crate::EntityKind;
use std::collections::HashMap;

/// Where a line stands in base, ours, theirs and the merge, by line number,
/// and how often it is there.
type Places = [(usize, u32); 4];

/// Words that make up a line in any block: one side's new `} else {` is not
/// the one that it deleted elsewhere.
const COMMON: &[&str] = &[
    "break", "continue", "default", "do", "else", "finally", "loop", "pass", "return", "try",
];

/// Whether a line is at top level, so not indented, and can be told from the
/// lines of other code.
fn telling(line: &str) -> bool {
    !line.starts_with(char::is_whitespace)
        && line
            .split(|c: char| !c.is_alphanumeric() && c != '_')
            .any(|word| !word.is_empty() && !COMMON.contains(&word))
}

/// Whether the top-level lines that all four texts hold once are in another
/// order in `merged` than a 3-way merge has them in: the order of the side
/// that changed it, or base's when neither did. When each side changed it in
/// its own way, any order can be right. Import lines are left out, as imports
/// merge as a set.
///
/// `renamed` holds the first lines of definitions that one side renamed, old
/// and new ([`super::renamed_lines`]). The lines are judged without them first,
/// and then once more with each pair as one line, so pairs can only add
/// refusals: what is broken without them stays broken.
pub(super) fn broken(
    src: Sources,
    parses: [&Parsed; 3],
    renamed: &[[&str; 2]],
    merged: &str,
) -> bool {
    let mut lines: HashMap<&str, Places> = HashMap::new();
    let mut start = 0;
    let mut imports = parses[0]
        .entities
        .iter()
        .filter(|e| e.kind == EntityKind::Import)
        .map(|e| &e.span)
        .peekable();
    for (n, whole) in src.base.split_inclusive('\n').enumerate() {
        let end = start + whole.len();
        while imports.next_if(|i| i.end <= start).is_some() {}
        let import = imports.peek().is_some_and(|i| i.start < end);
        start = end;
        let line = whole.trim_end();
        if telling(line) {
            let base = &mut lines.entry(line).or_default()[0];
            // An import counts as a line that is there twice.
            *base = (n, base.1 + 1 + u32::from(import));
        }
    }
    let new = renamed.iter().filter(|[_, new]| telling(new));
    let new: Vec<_> = new.filter(|[_, new]| !lines.contains_key(new)).collect();
    lines.retain(|_, p| p[0].1 == 1);
    for [_, new] in &new {
        lines.entry(*new).or_default();
    }
    for (v, text) in [src.ours, src.theirs, merged].into_iter().enumerate() {
        for (n, line) in text.lines().enumerate() {
            if let Some(places) = lines.get_mut(line.trim_end()) {
                let place = &mut places[v + 1];
                *place = (n, place.1 + 1);
            }
        }
    }
    // A new line isn't in base, so it is not one of these yet.
    if misordered(&lines) {
        return true;
    }
    if new.is_empty() {
        return false;
    }
    for [old, new] in new {
        let new = lines.remove(*new).unwrap_or_default();
        if let Some(old) = lines.get_mut(*old) {
            for (at, new) in old.iter_mut().zip(new) {
                *at = (at.0.max(new.0), at.1 + new.1);
            }
        }
    }
    misordered(&lines)
}

/// Whether the lines that are once in each text are in the wrong order in the
/// merge (see [`broken`]).
fn misordered(lines: &HashMap<&str, Places>) -> bool {
    let mut kept: Vec<[usize; 4]> = lines
        .values()
        .filter(|p| p.iter().all(|&(_, count)| count == 1))
        .map(|p| p.map(|(n, _)| n))
        .collect();
    kept.sort_unstable();
    let in_order = |kept: &[[usize; 4]], v: usize| kept.windows(2).all(|w| w[0][v] < w[1][v]);
    if !in_order(&kept, 1) {
        let theirs_moved = !in_order(&kept, 2);
        kept.sort_unstable_by_key(|k| k[1]);
        // Both moved code: fine only if they did the same.
        if theirs_moved && !in_order(&kept, 2) {
            return false;
        }
    } else {
        // Base's order too, if theirs kept it.
        kept.sort_unstable_by_key(|k| k[2]);
    }
    !in_order(&kept, 3)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_with_tree;
    use crate::Language;

    /// What [`broken`] says without and with the pair of `old1` and `new1`, for
    /// base, ours, theirs and the merge as calls separated by spaces.
    fn judge(texts: [&str; 4]) -> [bool; 2] {
        let texts = texts.map(|t| t.replace(' ', "();\n") + "();\n");
        let [base, ours, theirs, merged] = texts.each_ref().map(String::as_str);
        let src = Sources { base, ours, theirs };
        let parses =
            [base, ours, theirs].map(|t| parse_with_tree(Language::TypeScript, t).unwrap());
        let pair: &[_] = &[["old1();", "new1();"]];
        [&[], pair].map(|renamed| broken(src, parses.each_ref(), renamed, merged))
    }

    #[test]
    fn a_pair_that_moved_too_hides_no_wrong_order() {
        let got = judge(["a b old1", "b a old1", "new1 a b", "a b new1"]);
        assert_eq!(got, [true, true]);
    }

    #[test]
    fn a_pair_whose_old_line_is_still_there_hides_no_wrong_order() {
        let got = judge(["a old1", "old1 a", "a old1 new1", "a old1 new1"]);
        assert_eq!(got, [true, true]);
    }

    #[test]
    fn a_pair_shows_a_wrong_order() {
        let got = judge(["a old1", "old1 a", "a new1", "a new1"]);
        assert_eq!(got, [false, true]);
    }
}
