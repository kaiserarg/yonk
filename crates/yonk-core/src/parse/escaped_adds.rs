//! One member that both sides add to one TypeScript or JavaScript type, one of
//! them with an escape in its name. `'\x6b'` and `\u006b` stand for `k`, but
//! their keys are as written, so the merge takes the two for two members:
//!
//! ```ts
//! interface A {
//!   last(): void;
//!   '\x6b'(): 7; // ours
//!   k(): 8; // theirs
//! }
//! ```
//!
//! They are rival units ([`LanguagePack::rival_adds`](super::LanguagePack::rival_adds)):
//! they conflict where git's line merge has a conflict, as both sides adding
//! `k` does. Where git is clean, such as at two places, they stay two overloads.
//!
//! When `k` is in base, and one side adds `\u006b` while the other edits or
//! moves `k` ([`beside_changed`]), git's line merge decides if it conflicts, as
//! it does for a second `k`.

use super::member_spelling::{is_ecma, without_accessor, without_number};
use super::{split_member, unescape};
use crate::matching::{EntityChange, Side};
use crate::{Entity, EntityKind, Language};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// What a member is, whatever its spelling: its type, `get ` or `set ` if it
/// is an accessor, and the name it stands for.
type Member<'a> = (&'a str, &'a str, Cow<'a, str>);

/// The names of the members that ours and theirs add (ours', theirs') which
/// are one member in two spellings, at least one of them with an escape.
pub(super) fn rivals(base: &[Entity], ours: &[Entity], theirs: &[Entity]) -> [Vec<String>; 2] {
    let none = || [Vec::new(), Vec::new()];
    let has_escape = |v: &[Entity]| {
        v.iter()
            .any(|e| e.kind == EntityKind::Method && e.name.contains('\\'))
    };
    if !has_escape(ours) && !has_escape(theirs) {
        return none();
    }
    let keys = |v| -> HashSet<&str> { <[Entity]>::iter(v).map(|e| e.name.as_str()).collect() };
    let (in_base, in_ours, in_theirs) = (keys(base), keys(ours), keys(theirs));
    // What a side adds under a key that the other side doesn't have.
    let adds = |v, other: &HashSet<&str>| {
        let mut out: HashMap<Member, Vec<&str>> = HashMap::new();
        for e in <[Entity]>::iter(v).filter(|e| e.kind == EntityKind::Method) {
            let name = e.name.as_str();
            if in_base.contains(name) || other.contains(name) {
                continue;
            }
            if let Some(member) = member(name) {
                out.entry(member).or_default().push(name);
            }
        }
        out
    };
    let (ours, theirs) = (adds(ours, &in_theirs), adds(theirs, &in_ours));
    let mut out = none();
    for (member, o) in &ours {
        let Some(t) = theirs.get(member) else {
            continue;
        };
        if o.iter().chain(t).any(|name| name.contains('\\')) {
            out[0].extend(o.iter().map(|n| n.to_string()));
            out[1].extend(t.iter().map(|n| n.to_string()));
        }
    }
    out
}

/// Whether `rivals` are some members in two spellings ([`rivals`]) and nothing
/// else, such as test cases.
pub(crate) fn only_spellings(rivals: &[Vec<String>; 2]) -> bool {
    let mut names = rivals.iter().flatten().peekable();
    names.peek().is_some() && names.all(|name| member(name).is_some())
}

/// Whether one side adds a member that base has in another spelling, one of the
/// two with an escape, and the other side edits, deletes or moves base's.
/// `reordered` says whether ours and theirs put units in another order: which
/// of them moved is not always the one marked so.
pub(crate) fn beside_changed(
    lang: Language,
    changes: &[EntityChange],
    [base, ours, theirs]: [&[Entity]; 3],
    reordered: [bool; 2],
) -> bool {
    let escaped = |e: &Entity| e.kind == EntityKind::Method && e.name.contains('\\');
    if !is_ecma(lang) || ![base, ours, theirs].iter().any(|v| v.iter().any(escaped)) {
        return false;
    }
    let in_ours: fn(&EntityChange) -> &Side = |c| &c.ours;
    let in_theirs: fn(&EntityChange) -> &Side = |c| &c.theirs;
    let [ours_reordered, theirs_reordered] = reordered;
    [
        (ours, in_ours, in_theirs, theirs_reordered),
        (theirs, in_theirs, in_ours, ours_reordered),
    ]
    .into_iter()
    .any(|(units, adder, other, moved)| {
        // Each member the side adds, and whether its name has an escape.
        let mut added: HashMap<Member, bool> = HashMap::new();
        for c in changes {
            if c.base.is_some() || other(c).index.is_some() {
                continue;
            }
            if let Some((name, member)) = method_at(units, adder(c).index) {
                *added.entry(member).or_default() |= name.contains('\\');
            }
        }
        !added.is_empty()
            && changes
                .iter()
                .filter(|c| moved || other(c).change.is_changed())
                .filter_map(|c| method_at(base, c.base))
                .any(|(name, member)| {
                    added
                        .get(&member)
                        .is_some_and(|&escape| escape || name.contains('\\'))
                })
    })
}

/// The key of the method `units` has at `at`, and the member it is.
fn method_at(units: &[Entity], at: Option<usize>) -> Option<(&str, Member<'_>)> {
    let e = units.get(at?)?;
    let name = e.name.as_str();
    (e.kind == EntityKind::Method).then_some((name, member(name)?))
}

/// The member with the key `key`. `None` for a computed name that is no
/// string, for a private name, and for what is no member's name (a test case).
fn member(key: &str) -> Option<Member<'_>> {
    let (owner, last) = split_member(without_number(key))?;
    let name = without_accessor(last);
    let accessor = &last[..last.len() - name.len()];
    let literal = name
        .strip_prefix('[')
        .and_then(|n| n.strip_suffix(']'))
        .unwrap_or(name);
    let inside = ['\'', '"']
        .iter()
        .find_map(|&q| literal.strip_prefix(q)?.strip_suffix(q));
    let in_word = |c: char| c.is_alphanumeric() || "_$\\{}".contains(c);
    let text = match inside {
        Some(text) => text,
        None if name.chars().all(in_word) => name,
        None => return None,
    };
    // A name that can't be read, such as `'\1'`, is the same as one written
    // the same way.
    let name = unescape(text).unwrap_or(Cow::Borrowed(text));
    Some((owner, accessor, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_member_in_any_spelling() {
        for (key, accessor, name) in [
            ("A.k", "", "k"),
            (r"A.'\x6b'", "", "k"),
            (r#"A."\x6b""#, "", "k"),
            (r"A.\u006b", "", "k"),
            (r"A.\u{6b}#2", "", "k"),
            (r"A.get '\x6b'", "get ", "k"),
            (r"A.'a\x2db'", "", "a-b"),
            ("A.'a-b'", "", "a-b"),
            (r"A.['a\\b']", "", r"a\b"),
            (r"A.'\1'", "", r"\1"),
        ] {
            let want = ("A", accessor, Cow::Borrowed(name));
            assert_eq!(member(key), Some(want), "{key}");
        }
        for key in ["A.[k]", "A.#k", r"describe('a').it('\'')", "A.()", "f"] {
            assert_eq!(member(key), None, "{key}");
        }
    }
}
