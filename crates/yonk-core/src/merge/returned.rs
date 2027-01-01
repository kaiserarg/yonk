//! Code of base that reads as an addition of ours.
//!
//! Loose top-level code is folded into the unit before it. When ours deletes
//! that unit, the code it leaves behind is folded into another one, or is the
//! file's header or trailer: a unit only ours has, as if ours wrote it. But
//! base says where it belongs, so it can't go first at a shared anchor, as
//! ours' additions do (see `insertion_order`):
//!
//! ```ts
//! y100(100); // theirs added this line
//!
//! class C0 {} // ours deleted this class
//!
//! if (x1) { y1(); } // after the class in base: stays after `y100(100)`
//! ```

use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};

use super::{code_line, mentions, short_name, slice};
use crate::matching::EntityChange;
use crate::{Entity, EntityKind};

/// Words that say nothing about which statement a line is from.
const GENERIC: &[&str] = &[
    "async", "await", "begin", "break", "continue", "default", "defer", "do", "end", "export",
    "go", "loop", "pass", "return", "static", "try", "unsafe",
];

/// Words that open a later part of a statement (`except E:`). Such a line is
/// often the same in unrelated statements, whatever follows the word.
const CONTINUES: &[&str] = &["catch", "elif", "else", "except", "finally"];

/// The units only ours has that hold top-level code of a unit ours deleted,
/// each with that unit (the last one in layout order before it), as indices
/// into `changes`. One shared line is enough, if it is the deleted unit's own:
/// it occurs once in base and is no generic line like `else:`. When ours also
/// rewrote the code around it, the line would otherwise still run before what
/// theirs added above it.
pub(super) fn holders(
    changes: &[EntityChange],
    (base, base_src): (&[Entity], &str),
    (ours, ours_src): (&[Entity], &str),
) -> HashMap<usize, usize> {
    let mut found = HashMap::new();
    let mut gone: Vec<(usize, HashSet<&str>)> = Vec::new();
    // How often each line of base occurs; counted once it is needed.
    let counts = OnceCell::new();
    let once = |l: &str| {
        let counts = counts.get_or_init(|| {
            let mut n: HashMap<&str, usize> = HashMap::new();
            for l in base_src.lines().filter_map(code_line) {
                *n.entry(l).or_default() += 1;
            }
            n
        });
        counts.get(l) == Some(&1)
    };
    for (i, c) in changes.iter().enumerate() {
        match (c.base, c.ours.index, c.theirs.index) {
            (Some(_), None, _) => {
                if let Some(Some(text)) = slice(base_src, base, c.base) {
                    gone.push((i, loose(c, text).collect()));
                }
            }
            (None, Some(_), None) if !gone.is_empty() && c.kind != EntityKind::Method => {
                let Some(Some(text)) = slice(ours_src, ours, c.ours.index) else {
                    continue;
                };
                let code: Vec<&str> = loose(c, text).collect();
                let holder = gone
                    .iter()
                    .rev()
                    .find(|(_, was)| code.iter().any(|l| was.contains(l) && once(l)));
                if let Some(&(holder, _)) = holder {
                    found.insert(i, holder);
                }
            }
            _ => {}
        }
    }
    found
}

/// The lines that show which top-level code a unit holds, without those up to
/// the one that names its definition (`#[test]` is no sign of the same code):
/// the unindented ones that are [`telling`], and the body of an opener that
/// is not (`try:`). A handler's body is often the same in unrelated code.
fn loose<'a>(c: &'a EntityChange, text: &'a str) -> impl Iterator<Item = &'a str> {
    let named = c.kind != EntityKind::Interstitial;
    let name = short_name(&c.name);
    let skip = match named {
        true => text
            .lines()
            .position(|l| mentions(l, name))
            .map_or(0, |n| n + 1),
        false => 0,
    };
    let mut in_body = false;
    text.lines().skip(skip).filter_map(move |l| {
        let code = code_line(l);
        let counts = if l.starts_with([' ', '\t']) {
            in_body
        } else {
            if !l.trim().is_empty() {
                in_body = !continues(l) && !telling(l);
            }
            !continues(l)
        };
        code.filter(|l| counts && telling(l))
    })
}

/// Whether a line closes or goes on with a statement that began above it.
fn continues(line: &str) -> bool {
    line.starts_with(['}', ')', ']']) || words(line).next().is_some_and(|w| CONTINUES.contains(&w))
}

/// Whether a line holds more than punctuation and [`GENERIC`] words.
pub(super) fn telling(line: &str) -> bool {
    words(line).any(|w| !GENERIC.contains(&w))
}

fn words(line: &str) -> impl Iterator<Item = &str> {
    line.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
        .filter(|w| !w.is_empty())
}
