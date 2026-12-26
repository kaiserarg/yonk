//! Names each side added inside a one-line Python list (bead yonk-cw5k9.41).
//!
//! `KINDS = [Kind.RED, Kind.BLUE]` conflicts when each side puts another name
//! between the two: it is one line, and `list_append` only takes names added
//! at the end. [`merge`] keeps them all, ours' first where both added at one
//! place, when nothing but such additions happened to the list.
//!
//! Everything else stays a conflict: a name removed or moved, an item that is
//! no plain dotted name, a name that is there twice (also under another path,
//! `shop.Kind.RED`) or that both sides added, a comment, a tuple, a list over
//! several lines or not at the top level. So does a new name under a path no
//! item of base has (`Other.GREEN`), a list whose uses changed or that is read
//! by position, a line both sides added elsewhere, and a new name that the
//! other side used, or whose definition or import it touched (see
//! [`uses_hold`]).

use std::collections::{HashMap, HashSet};

use super::beside_statement::only;
use super::object_keys::{literal, Literal, Shape};
use crate::{EntityKind, Language};

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files`, whose line
/// merge conflicts.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if lang != Language::Python || kind != EntityKind::Constant {
        return None;
    }
    let read = |text| literal(lang, text, Shape::List).filter(plain);
    let [base, ours, theirs] = [read(texts[0])?, read(texts[1])?, read(texts[2])?];
    let frame = |l: &Literal| (l.pre.to_owned(), l.head.to_owned(), l.tail.to_owned());
    if base.items.is_empty()
        || [&ours, &theirs]
            .iter()
            .any(|side| frame(side) != frame(&base) || side.post != base.post)
    {
        return None;
    }
    let (from_ours, from_theirs) = (added(&base, &ours)?, added(&base, &theirs)?);
    let new = [from_ours.concat(), from_theirs.concat()];
    // A new path (`Other.X`) may rest on an import the other side dropped.
    let paths: HashSet<&str> = base.items.iter().map(|it| path(it.text)).collect();
    if !new.iter().flatten().all(|name| paths.contains(path(name))) {
        return None;
    }
    // No new name may be there already or come twice, also not under two paths.
    let mut seen: HashSet<&str> = base.items.iter().map(|it| last(it.text)).collect();
    if !new.iter().flatten().all(|name| seen.insert(last(name)))
        || !uses_hold(&base, &new, texts, files)?
    {
        return None;
    }

    let mut items: Vec<&str> = Vec::new();
    for (i, (o, t)) in from_ours.iter().zip(&from_theirs).enumerate() {
        items.extend(o);
        items.extend(t);
        items.extend(base.items.get(i).map(|it| it.text));
    }
    let inside = items.join(", ");
    let merged = [base.pre, base.head, &inside, base.tail, base.post].concat();
    // Read it again: it must hold exactly the items meant.
    let again = read(&merged)?;
    (again.items.iter().map(|it| it.text).eq(items)
        && again.pre == base.pre
        && again.post == base.post)
        .then_some(merged)
}

/// Whether `list` is a list of different plain dotted names on one line at the
/// top level, without a comment, and all there is in its unit.
fn plain(list: &Literal) -> bool {
    let line = list.pre.trim_start_matches(['\n', '\r']);
    let mut seen = HashSet::new();
    !list.tuple
        && !line.contains(['\n', '#'])
        && !line.starts_with(char::is_whitespace)
        && ![list.head, list.tail].iter().any(|s| s.contains('\n'))
        && list.items.iter().skip(1).all(|it| it.lead == " ")
        && list
            .post
            .strip_prefix(']')
            .is_some_and(|rest| rest.trim().is_empty())
        && list
            .items
            .iter()
            .all(|it| dotted(it.text) && seen.insert(it.text))
}

/// Whether `text` is names joined by dots: `Kind.RED`, not `RED`.
fn dotted(text: &str) -> bool {
    text.contains('.')
        && text.split('.').all(|name| {
            !name.starts_with(|c: char| c.is_ascii_digit())
                && !name.is_empty()
                && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// The last part of a dotted name: `RED` of `Kind.RED`.
fn last(name: &str) -> &str {
    name.rsplit('.').next().unwrap_or(name)
}

/// What comes before the last part of a dotted name: `shop.Kind` of
/// `shop.Kind.RED`.
fn path(name: &str) -> &str {
    name.rsplit_once('.').map_or("", |(path, _)| path)
}

/// The names `side` added before each item of `base`, and after the last one.
/// `None` when it added none, or removed or moved an item of `base`.
fn added<'a>(base: &Literal, side: &Literal<'a>) -> Option<Vec<Vec<&'a str>>> {
    let mut gaps = vec![Vec::new()];
    let mut left = base.items.iter().peekable();
    for item in &side.items {
        if left.next_if(|b| b.text == item.text).is_some() {
            gaps.push(Vec::new());
        } else {
            gaps.last_mut()?.push(item.text);
        }
    }
    (left.next().is_none() && side.items.len() > base.items.len()).then_some(gaps)
}

/// Whether the rest of the three files allows a list with the names `new` of
/// both sides:
///
/// - the lines that use the list are the same in all three. Else both sides
///   may have changed `len(KINDS) == 2` to `3`;
/// - no line was [added by both](added_by_both). It may be such a count that
///   does not name the list: `COUNT = 2`, now `3`;
/// - none reads it [by position](by_position), and no file calls `zip` or
///   `enumerate`, whose arguments may be on other lines;
/// - neither side changed or added a line with the last part of a name the
///   other side added. Else it may have put that name in another list;
/// - each side still has every base line with another part of such a name. Else
///   it may have removed or renamed what the name stands for.
fn uses_hold(
    base: &Literal,
    new: &[Vec<&str>; 2],
    texts: [&str; 3],
    files: [&str; 3],
) -> Option<bool> {
    let list = base
        .pre
        .trim_start()
        .split(|c: char| !c.is_alphanumeric() && c != '_')
        .next()
        .filter(|name| !name.is_empty())?;
    let mut rest = [const { Vec::new() }; 3];
    for ((lines, file), text) in rest.iter_mut().zip(files).zip(texts) {
        let at = only(file, text)?;
        let (before, after) = (file.get(..at.start)?, file.get(at.end..)?);
        lines.extend(before.lines().chain(after.lines()).map(str::trim));
    }
    let [b, o, t] = &rest;

    let uses = with_name(b, list);
    if uses != with_name(o, list) || uses != with_name(t, list) {
        return Some(false);
    }
    if added_by_both(b, o, t) {
        return Some(false);
    }
    let pairs_up = |line: &&str| line.contains("zip(") || line.contains("enumerate(");
    if uses.iter().any(|line| by_position(line, list)) || rest.iter().flatten().any(pairs_up) {
        return Some(false);
    }

    Some([(&new[0], t), (&new[1], o)].iter().all(|(names, other)| {
        if names
            .iter()
            .map(|name| last(name))
            .any(|name| with_name(other, name) != with_name(b, name))
        {
            return false;
        }
        let parts: HashSet<&str> = names.iter().flat_map(|n| n.split('.')).collect();
        parts.iter().all(|part| {
            let mut have = counts(&with_name(other, part));
            with_name(b, part)
                .iter()
                .all(|line| match have.get_mut(line) {
                    Some(n) if *n > 0 => {
                        *n -= 1;
                        true
                    }
                    _ => false,
                })
        })
    }))
}

/// Whether both sides have some line, blank ones aside, more often than base.
fn added_by_both(base: &[&str], ours: &[&str], theirs: &[&str]) -> bool {
    let [base, ours, theirs] = [base, ours, theirs].map(counts);
    let of = |lines: &HashMap<&str, usize>, line| lines.get(line).copied().unwrap_or(0);
    ours.iter().any(|(line, &n)| {
        let before = of(&base, line);
        !line.is_empty() && n > before && of(&theirs, line) > before
    })
}

/// How often each of `lines` is there.
fn counts<'a>(lines: &[&'a str]) -> HashMap<&'a str, usize> {
    let mut counts = HashMap::new();
    for line in lines {
        *counts.entry(*line).or_default() += 1;
    }
    counts
}

/// Whether `line` reads or changes `list` by position: `KINDS[0]`,
/// `KINDS.index(x)`, `KINDS.pop()`, `KINDS.insert(0, x)`, `a, b = KINDS` or
/// `f(*KINDS)`.
fn by_position(line: &str, list: &str) -> bool {
    let code = line.split('#').next().unwrap_or(line);
    let unpacks = code
        .rsplit_once('=')
        .is_some_and(|(to, from)| from.trim() == list && to.contains(','));
    unpacks
        || line.match_indices(list).any(|(i, _)| {
            let spread = line
                .get(..i)
                .is_some_and(|before| before.trim_end().ends_with('*'));
            spread
                || line.get(i + list.len()..).is_some_and(|after| {
                    let after = after.trim_start();
                    ["[", ".index(", ".pop(", ".insert("]
                        .iter()
                        .any(|read| after.starts_with(read))
                })
        })
}

/// Those of `lines` that mention `name`.
fn with_name<'a>(lines: &[&'a str], name: &str) -> Vec<&'a str> {
    let uses = |line: &&&str| super::mentions(line, name);
    lines.iter().filter(uses).copied().collect()
}
