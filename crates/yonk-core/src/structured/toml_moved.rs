//! Keys that one side of a TOML merge moved to another table, by deleting or
//! renaming a header or by putting a new one above them, and that the other
//! side deleted or moved too.
//!
//! To the key-level merge the old key is gone on both sides and the new one is
//! added by one side, so it keeps the new one: a key the other side deleted
//! comes back, or a table that both sides renamed stands twice. Git's line
//! merge sees both sides change the same lines.

use super::keyed;
use super::toml::{units, Def};
use std::collections::HashSet;

/// A key, or a table with no keys of its own, and where it stands.
struct Placed<'a> {
    /// The path from the root of the file.
    path: Vec<String>,
    /// The last segments of `path`, as written on the key's own line: they
    /// stay the same when only the header above changes.
    own: Vec<String>,
    /// The key's lines, without the space around them.
    text: &'a str,
    /// Under an `[[array]]`, where many elements have the same path.
    in_array: bool,
}

/// What `text` holds; `None` when a line is beyond the scan.
fn placed(text: &str) -> Option<Vec<Placed<'_>>> {
    let lines = keyed::lines(text);
    let units = units(&lines)?;
    let at = |i: usize| lines.get(i).map_or(text.len(), |l| l.0);
    let mut arrays: Vec<&[String]> = Vec::new();
    let mut table: &[String] = &[];
    let mut in_array = false;
    let mut out = Vec::with_capacity(units.len());
    for (n, u) in units.iter().enumerate() {
        if u.kind == Def::Item {
            out.push(Placed {
                path: [table, &u.path].concat(),
                own: u.path.clone(),
                text: text[at(u.lo)..at(u.hi)].trim(),
                in_array,
            });
            continue;
        }
        table = &u.path;
        if u.kind == Def::Array {
            arrays.push(table);
        }
        in_array = arrays.iter().any(|a| table.starts_with(a));
        if !units.get(n + 1).is_some_and(|next| next.kind == Def::Item) {
            out.push(Placed {
                path: u.path.clone(),
                own: Vec::new(),
                text: "",
                in_array,
            });
        }
    }
    Some(out)
}

/// One version's keys, to look up.
struct Side<'a> {
    keys: Vec<Placed<'a>>,
    paths: HashSet<Vec<String>>,
    texts: HashSet<(Vec<String>, &'a str)>,
}

impl<'a> Side<'a> {
    fn new(text: &'a str) -> Option<Self> {
        let keys = placed(text)?;
        Some(Side {
            paths: keys.iter().map(|k| k.path.clone()).collect(),
            texts: keys.iter().map(|k| (k.path.clone(), k.text)).collect(),
            keys,
        })
    }

    /// Whether `key` stands here at its path. In an array the text must be the
    /// same too, since another element may have the same key.
    fn has(&self, key: &Placed<'_>) -> bool {
        if key.in_array {
            self.has_text(key)
        } else {
            self.paths.contains(&key.path)
        }
    }

    fn has_text(&self, key: &Placed<'_>) -> bool {
        self.texts.contains(&(key.path.clone(), key.text))
    }
}

/// The new keys of a side, by their own name.
#[derive(Default)]
struct New<'s> {
    /// With their text, those at a place that is new.
    texts: HashSet<(&'s [String], &'s str)>,
    /// With their text, those outside an array, where the place may be an old
    /// one: the `version` of a lockfile's first package lands on the lockfile's
    /// own `version`.
    landed: HashSet<(&'s [String], &'s str)>,
    /// Those at a new place outside an array.
    names: HashSet<&'s [String]>,
}

/// Whether a key of base that neither side has at its old place stands at a
/// new one on one side only, or at two different new ones.
pub(super) fn moved_and_gone(base: &str, ours: &str, theirs: &str) -> bool {
    let (Some(b), Some(o), Some(t)) = (Side::new(base), Side::new(ours), Side::new(theirs)) else {
        return false;
    };
    let mut gone = b.keys.iter().filter(|k| !o.has(k) && !t.has(k)).peekable();
    if gone.peek().is_none() {
        return false;
    }
    let (new_o, new_t) = (new_keys(&b, &o, &t), new_keys(&b, &t, &o));
    gone.any(|k| {
        let (name, same) = (k.own.as_slice(), (k.own.as_slice(), k.text));
        new_o.texts.contains(&same)
            || new_t.texts.contains(&same)
            || (k.in_array && (new_o.landed.contains(&same) || new_t.landed.contains(&same)))
            // Both moved it, and both changed its value.
            || (!k.in_array && new_o.names.contains(name) && new_t.names.contains(name))
    })
}

/// What `side` has that base and `other` do not.
fn new_keys<'s>(base: &Side<'_>, side: &'s Side<'_>, other: &Side<'_>) -> New<'s> {
    let mut new = New::default();
    for k in &side.keys {
        if base.has_text(k) || other.has_text(k) {
            continue;
        }
        let name = k.own.as_slice();
        if !k.in_array {
            new.landed.insert((name, k.text));
        }
        if !base.has(k) {
            new.texts.insert((name, k.text));
            if !k.in_array {
                new.names.insert(name);
            }
        }
    }
    new
}
