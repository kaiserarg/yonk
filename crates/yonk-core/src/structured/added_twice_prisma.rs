//! `*.prisma` files: refuse a clean line merge that leaves a name twice in one
//! block, puts a new name in the wrong block or loses it from its own.
//!
//! These files are not merged by name: the result is always git's line merge.
//! Only where that merge is clean does the caller write a whole-file conflict
//! instead, for one of three reasons ([`added_twice`]):
//!
//! - One block repeats a name more often than in base, ours and theirs each:
//!   both sides added the name in different places, and `prisma validate`
//!   refuses the file. Equal lines conflict too.
//! - One block holds a name that it holds in neither ours nor theirs
//!   ([`misplaced`]): one side added a similar block just above, git matched
//!   the old block with it, and the other side's new field went there. A block
//!   that one side renamed may take what the other side added to it under its
//!   old name ([`renamed`]). The texts can't tell a rename from a new similar
//!   block beside an old one that was renamed and reworked: any other new block
//!   that shares a name with the old one makes the rename uncertain, and it is a
//!   conflict, for added and for removed fields. Only another block's plain
//!   rename ([`moved`]) doesn't count. Not recognised is a rework that shares no
//!   name with the old block, or has exactly the names of another deleted block.
//! - One block lacks a name that one side added to it ([`lost`]): the similar
//!   block already had that name, so git took the two added lines for one. A
//!   block under a new name counts as added with all its names, but one that
//!   the other side removed from the block's old version ([`removed`]) is not
//!   lost.
//!
//! What counts are the fields of a `model`, `type` or `view` and the values of
//! an `enum`, for each block on its own. `@@` attributes, comments and the
//! settings of a `datasource` or `generator` don't count.
//!
//! The reader is a small scanner that knows blocks, brackets, strings and
//! comments. It gives up (git's result is kept) on what it can't read with
//! certainty: any other block or top-level line, a block written on one line,
//! an unclosed block, bracket, string or comment, a comment over several lines
//! that starts after other text, a lone `\r`, and a line in a block that is
//! neither a field or value, an attribute nor the rest of a bracket.

use std::collections::{HashMap, HashSet};

const BLANK: [char; 3] = [' ', '\t', '\r'];

/// The first name, in sorted order and with its block (`T.n`), that `merged`
/// repeats in one block more often than each of `sides` (base, ours, theirs)
/// does; without one, the first that is in the wrong block, then the first that
/// is lost from its own. `None` when there is none or a version can't be read
/// with certainty.
pub(super) fn added_twice(sides: [&str; 3], merged: &str) -> Option<String> {
    let [base, ours, theirs] = sides;
    // Only one side changed anything, or both did the same. A merge that equals
    // one side for any other reason may have lost what the other added.
    if (merged == ours && (theirs == base || theirs == ours)) || (merged == theirs && ours == base)
    {
        return None;
    }
    let (base, ours, theirs) = (strip(base)?, strip(ours)?, strip(theirs)?);
    let merged = strip(merged)?;
    let sides = [blocks(&base)?, blocks(&ours)?, blocks(&theirs)?];
    let merged = blocks(&merged)?;

    let mut twice = repeats(&merged);
    if !twice.is_empty() {
        for side in &sides {
            let had = repeats(side);
            twice.retain(|name, n| *n > had.get(name).copied().unwrap_or(0));
        }
    }
    let [base, ours, theirs] = &sides;
    if let Some(name) = twice.into_keys().min() {
        return Some(name);
    }
    let (base, ours, theirs) = (names(base), names(ours), names(theirs));
    let merged = names(&merged);
    misplaced(&base, &ours, &theirs, &merged).or_else(|| lost(&base, [&ours, &theirs], &merged))
}

/// The names each block holds, by the block's name.
type Names<'a> = HashMap<&'a str, HashSet<&'a str>>;

/// The [`Names`] of `blocks`, without settings. Blocks of one name are one.
fn names<'a>(blocks: &[Block<'a>]) -> Names<'a> {
    let mut names = Names::new();
    for block in blocks.iter().filter(|b| b.kind != Kind::Settings) {
        names
            .entry(block.name)
            .or_default()
            .extend(block.counts.keys());
    }
    names
}

/// Whether `block` holds `name`.
fn holds(names: &Names<'_>, block: &str, name: &str) -> bool {
    names.get(block).is_some_and(|held| held.contains(name))
}

/// The first name (`T.n`) that a block of `merged` holds and the same block of
/// `ours` and of `theirs` doesn't, unless one side [`renamed`] the block.
fn misplaced(
    base: &Names<'_>,
    ours: &Names<'_>,
    theirs: &Names<'_>,
    merged: &Names<'_>,
) -> Option<String> {
    merged
        .iter()
        .flat_map(|(block, held)| held.iter().map(move |name| (*block, *name)))
        .filter(|(block, name)| !holds(ours, block, name) && !holds(theirs, block, name))
        .filter(|(block, name)| {
            !renamed(base, ours, theirs, merged, block, name)
                && !renamed(base, theirs, ours, merged, block, name)
        })
        .min()
        .map(|(block, name)| format!("{block}.{name}"))
}

/// The first name (`T.n`) that one of `sides` added to a block, and that the
/// same block of `merged` lacks, unless the other side [`removed`] it. A block
/// that `merged` doesn't have is not judged.
fn lost(base: &Names<'_>, sides: [&Names<'_>; 2], merged: &Names<'_>) -> Option<String> {
    let [ours, theirs] = sides;
    [(ours, theirs), (theirs, ours)]
        .into_iter()
        .flat_map(|(side, other)| {
            side.iter()
                .filter(|(block, _)| merged.contains_key(*block))
                .flat_map(|(block, held)| held.iter().map(move |name| (*block, *name)))
                .filter(|(block, name)| !holds(base, block, name) && !holds(merged, block, name))
                .filter(move |(block, name)| !removed(base, side, other, merged, block, name))
        })
        .min()
        .map(|(block, name)| format!("{block}.{name}"))
}

/// Whether `side` renamed a block of base to `block`, and `other` added `name`
/// to it under its old name.
fn renamed(
    base: &Names<'_>,
    side: &Names<'_>,
    other: &Names<'_>,
    merged: &Names<'_>,
    block: &str,
    name: &str,
) -> bool {
    !other.contains_key(block)
        && base.iter().any(|(old, had)| {
            !had.contains(name) && holds(other, old, name) && was(base, side, merged, old, block)
        })
}

/// Whether `side` renamed a block of base to `block`, and `other` removed (or
/// renamed) its `name`. `other` may have the block under either name, as both
/// sides may have renamed it alike.
fn removed(
    base: &Names<'_>,
    side: &Names<'_>,
    other: &Names<'_>,
    merged: &Names<'_>,
    block: &str,
    name: &str,
) -> bool {
    base.iter().any(|(old, had)| {
        had.contains(name)
            && (other.contains_key(old) || other.contains_key(block))
            && !holds(other, old, name)
            && !holds(other, block, name)
            && was(base, side, merged, old, block)
    })
}

/// Whether `side` renamed base's block `old` to `block`. The old block must be
/// gone from `side` and `merged`, and share a name with `block`. It may share
/// none with any other block that `side` added, as that could be the renamed one
/// instead, unless that block fits less well and is another block's plain rename
/// ([`moved`]). No other block that is gone may share more names with `block`.
fn was(base: &Names<'_>, side: &Names<'_>, merged: &Names<'_>, old: &str, block: &str) -> bool {
    let (Some(had), Some(new)) = (base.get(old), side.get(block)) else {
        return false;
    };
    let gone = |name: &str| !side.contains_key(name) && !merged.contains_key(name);
    let shared = common(new, had);
    shared > 0
        && !base.contains_key(block)
        && gone(old)
        && side
            .iter()
            .filter(|(z, _)| **z != block && !base.contains_key(*z))
            .all(|(_, held)| {
                let both = common(held, had);
                both == 0 || (both < shared && moved(base, side, merged, old, held))
            })
        && base
            .iter()
            .filter(|(z, _)| gone(z))
            .all(|(_, held)| common(new, held) <= shared)
}

/// Whether a block that `side` added with the names `held` is the plain rename
/// of a block of base other than `old`: one that is gone from `side` and
/// `merged` had exactly these names, and no second block that `side` added has.
fn moved(
    base: &Names<'_>,
    side: &Names<'_>,
    merged: &Names<'_>,
    old: &str,
    held: &HashSet<&str>,
) -> bool {
    base.iter().any(|(z, had)| {
        *z != old && had == held && !side.contains_key(z) && !merged.contains_key(z)
    }) && side
        .iter()
        .filter(|(z, new)| !base.contains_key(*z) && *new == held)
        .count()
        == 1
}

/// How many names `a` and `b` share.
fn common(a: &HashSet<&str>, b: &HashSet<&str>) -> usize {
    a.intersection(b).count()
}

/// What the lines of a block hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `model`, `type`, `view`.
    Fields,
    /// `enum`.
    Values,
    /// `datasource`, `generator`: nothing that counts.
    Settings,
}

/// One block.
struct Block<'a> {
    kind: Kind,
    name: &'a str,
    counts: HashMap<&'a str, usize>,
    /// Open `(` and `[`; 0 once the block is read.
    depth: usize,
}

/// The names (`T.n`) that one of `blocks` holds more than once, with the number
/// of surplus copies.
fn repeats(blocks: &[Block<'_>]) -> HashMap<String, usize> {
    let mut repeats = HashMap::new();
    for block in blocks {
        for (name, n) in block.counts.iter().filter(|(_, n)| **n > 1) {
            *repeats.entry(format!("{}.{name}", block.name)).or_insert(0) += n - 1;
        }
    }
    repeats
}

/// The blocks of `text`, which [`strip`] returned; `None` when they are not
/// certain.
fn blocks(text: &str) -> Option<Vec<Block<'_>>> {
    let mut blocks = Vec::new();
    let mut open: Option<Block<'_>> = None;
    for line in text.split('\n') {
        let line = line.trim_matches(BLANK);
        if line.is_empty() {
            continue;
        }
        let Some(block) = &mut open else {
            open = Some(block_start(line)?);
            continue;
        };
        if line == "}" && block.depth == 0 {
            blocks.extend(open.take());
            continue;
        }
        // A line that starts inside a bracket goes on with an attribute.
        if block.depth == 0 && !line.starts_with("@@") {
            let name = match block.kind {
                Kind::Fields => Some(field(line)?),
                Kind::Values => Some(value(line)?),
                Kind::Settings => None,
            };
            if let Some(name) = name {
                *block.counts.entry(name).or_insert(0) += 1;
            }
        }
        for c in line.chars() {
            match c {
                '(' | '[' => block.depth += 1,
                ')' | ']' => block.depth = block.depth.checked_sub(1)?,
                '{' | '}' => return None,
                _ => {}
            }
        }
    }
    open.is_none().then_some(blocks)
}

/// The block that `line` opens: exactly `<keyword> <name> {`.
fn block_start(line: &str) -> Option<Block<'_>> {
    let (keyword, name) = line.strip_suffix('{')?.split_once(BLANK)?;
    let kind = match keyword {
        "model" | "type" | "view" => Kind::Fields,
        "enum" => Kind::Values,
        "datasource" | "generator" => Kind::Settings,
        _ => return None,
    };
    let (name, rest) = identifier(name.trim_matches(BLANK))?;
    rest.is_empty().then(|| Block {
        kind,
        name,
        counts: HashMap::new(),
        depth: 0,
    })
}

/// The name of the field on `line`: `n Int ...`, or `n: Int ...` as in old
/// schemas.
fn field(line: &str) -> Option<&str> {
    let (name, rest) = identifier(line)?;
    let after = rest.trim_start_matches(BLANK);
    let ty = after.strip_prefix(':').unwrap_or(after);
    let apart = ty.len() < rest.len();
    let typed = ty
        .trim_start_matches(BLANK)
        .starts_with(char::is_alphabetic);
    (apart && typed).then_some(name)
}

/// The name of the enum value on `line`: `A`, or `A @map("a")`.
fn value(line: &str) -> Option<&str> {
    let (name, rest) = identifier(line)?;
    let after = rest.trim_start_matches(BLANK);
    let attribute = after.len() < rest.len() && after.starts_with('@');
    (rest.is_empty() || attribute).then_some(name)
}

/// The identifier `text` starts with, and what follows it.
fn identifier(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-')))
        .unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// `text` without its comments and with every string empty, so that each
/// bracket left is a real one; `None` when that is not certain.
fn strip(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    // Whether the line so far holds anything but blanks and comments.
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => started = false,
            '\r' if chars.peek() != Some(&'\n') => return None,
            ' ' | '\t' | '\r' => {}
            '"' => {
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\n' | '\r' => return None,
                        '\\' if matches!(chars.next()?, '\n' | '\r') => return None,
                        _ => {}
                    }
                }
                started = true;
                out.push('"');
            }
            '/' if chars.peek() == Some(&'/') => {
                // Up to the line end, which the next round reads.
                while chars.next_if(|c| !matches!(c, '\n' | '\r')).is_some() {}
                continue;
            }
            '/' if chars.next_if_eq(&'*').is_some() => {
                let mut star = false;
                loop {
                    let c = chars.next()?;
                    if star && c == '/' {
                        break;
                    }
                    if c == '\n' && started {
                        return None;
                    }
                    star = c == '*';
                }
                out.push(' ');
                continue;
            }
            _ => started = true,
        }
        out.push(c);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_repeats() {
        /// A text and its repeats, `None` when they are not certain.
        type Case<'a> = (&'a str, Option<&'a [(&'a str, usize)]>);
        let cases: &[Case<'_>] = &[
            ("", Some(&[])),
            (
                "\u{feff}model T{\r\n n Int\r\n\tn\tInt\r\n}\r\n",
                Some(&[("T.n", 1)]),
            ),
            ("type T {\nn Int\nn: Int\nn :Int[]\n}", Some(&[("T.n", 2)])),
            ("view T {\nn Int\nN Int\n}\nview U {\nn Int\n}", Some(&[])),
            // Each block counts on its own, also under one name.
            ("model T {\nn Int\n}\nmodel T {\nn Int\n}", Some(&[])),
            (
                "enum E {\nA\nA @map(\"}\") // A\n@@map(\"A\")\n}",
                Some(&[("E.A", 1)]),
            ),
            ("generator g {\na = [\n\"x\",\n]\na = 1\n}", Some(&[])),
            ("/* model\n{ */ model T { // {\n/// n Int\n}", Some(&[])),
            (
                "model T {\n/* a **/ n Int\n/* n Int\n*/ n Int\n}",
                Some(&[("T.n", 1)]),
            ),
            (
                "model T {\nn S @default(\"\\\"//{\")\nn S\n}",
                Some(&[("T.n", 1)]),
            ),
            (
                "model T {\nn S @a(\n)\n@@index([\nn,\nn\n])\nn S\n}",
                Some(&[("T.n", 1)]),
            ),
            // Not certain.
            ("T {\n}", None),
            ("table T {\n}", None),
            ("model T U {\n}", None),
            ("model {\n}", None),
            ("model T\n{\n}", None),
            ("model T { }", None),
            ("type A = Int", None),
            ("}", None),
            ("model T {\nn Int", None),
            ("model T {\nn Int }", None),
            ("model T {\nn Int {\n}", None),
            ("model T {\nn\n}", None),
            ("model T {\nn: \n}", None),
            ("model T {\nn @id\n}", None),
            ("model T {\nn? Int\n}", None),
            ("model T {\n@id\n}", None),
            ("enum T {\nA B\n}", None),
            ("enum T {\nA@map\n}", None),
            ("model T {\nn Int)\n}", None),
            ("model T {\n@@index([a)\n}", None),
            ("model T {\nn S @a(\"x\n\")\n}", None),
            ("model T {\nn S @a(\"\\\n\")\n}", None),
            ("model T {\nn S @a(\"\\", None),
            ("model T {\nn Int /* a\n*/ n Int\n}", None),
            ("/*/", None),
            ("model T {\rn Int\n}", None),
        ];
        for (text, want) in cases {
            let stripped = strip(text);
            let got = stripped.as_deref().and_then(blocks).map(|all| {
                let mut all: Vec<_> = repeats(&all).into_iter().collect();
                all.sort();
                all
            });
            let want = want.map(|w| w.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect());
            assert_eq!(got, want, "{text:?}");
        }
    }

    #[test]
    fn finds_names_in_the_wrong_block() {
        /// Models by name, each with its fields.
        type Models<'a> = &'a [(&'a str, &'a str)];
        let text = |models: Models<'_>| {
            let mut text = String::new();
            for (name, fields) in models {
                text.push_str(&format!("model {name} {{\n"));
                for field in fields.chars() {
                    text.push_str(&format!("{field} Int\n"));
                }
                text.push_str("}\n");
            }
            text
        };
        let base: Models<'_> = &[("P", "abc")];
        let theirs: Models<'_> = &[("P", "abcs")];
        /// Base, ours, theirs, merged and the name found.
        type Case<'a> = ([Models<'a>; 4], Option<&'a str>);
        let cases: &[Case<'_>] = &[
            // Only added to a new block, while the old one is still there.
            (
                [
                    base,
                    &[("U", "abc"), ("P", "a")],
                    theirs,
                    &[("U", "abcs"), ("P", "a")],
                ],
                Some("U.s"),
            ),
            // Both sides added it, and one copy is in the wrong block.
            (
                [
                    base,
                    &[("U", "abc"), ("P", "as")],
                    theirs,
                    &[("U", "abcs"), ("P", "as")],
                ],
                Some("U.s"),
            ),
            // In a block that base has too.
            (
                [
                    &[("P", "abc"), ("Q", "abc")],
                    &[("Q", "abc"), ("P", "abc")],
                    &[("P", "abcs"), ("Q", "abc")],
                    &[("Q", "abcs"), ("P", "abc")],
                ],
                Some("Q.s"),
            ),
            // Renamed.
            ([base, &[("R", "abc")], theirs, &[("R", "abcs")]], None),
            // Renamed, and another new block shares a name with the old one.
            (
                [
                    base,
                    &[("N", "aq"), ("R", "abc")],
                    theirs,
                    &[("N", "aq"), ("R", "abcs")],
                ],
                Some("R.s"),
            ),
            // Renamed, and the other new block shares none.
            (
                [
                    base,
                    &[("N", "xq"), ("R", "abc")],
                    theirs,
                    &[("N", "xq"), ("R", "abcs")],
                ],
                None,
            ),
            // A new similar block above the old one, renamed and reworked.
            (
                [
                    base,
                    &[("U", "abc"), ("R", "ax")],
                    theirs,
                    &[("U", "abcs"), ("R", "ax")],
                ],
                Some("U.s"),
            ),
            (
                [
                    base,
                    &[("U", "abc"), ("R", "ax")],
                    &[("P", "ab")],
                    &[("U", "ab"), ("R", "ax")],
                ],
                Some("U.c"),
            ),
            // Two plain renames.
            (
                [
                    &[("P", "abc"), ("Q", "at")],
                    &[("R", "abc"), ("S", "at")],
                    &[("P", "abcs"), ("Q", "at")],
                    &[("R", "abcs"), ("S", "at")],
                ],
                None,
            ),
            (
                [
                    &[("P", "abc"), ("Q", "at")],
                    &[("R", "abc"), ("S", "at")],
                    &[("P", "ab"), ("Q", "at")],
                    &[("R", "ab"), ("S", "at")],
                ],
                None,
            ),
            // A plain rename doesn't excuse a third new block.
            (
                [
                    &[("P", "abc"), ("Q", "at")],
                    &[("U", "abc"), ("R", "ax"), ("S", "at")],
                    &[("P", "abcs"), ("Q", "at")],
                    &[("U", "abcs"), ("R", "ax"), ("S", "at")],
                ],
                Some("U.s"),
            ),
            // Two new blocks have the names of the other deleted block.
            (
                [
                    &[("P", "abc"), ("Q", "at")],
                    &[("U", "abc"), ("R", "at"), ("S", "at")],
                    &[("P", "abcs"), ("Q", "at")],
                    &[("U", "abcs"), ("R", "at"), ("S", "at")],
                ],
                Some("U.s"),
            ),
            (
                [
                    base,
                    &[("N", "aq"), ("R", "abc")],
                    theirs,
                    &[("N", "aqs"), ("R", "abc")],
                ],
                Some("N.s"),
            ),
            // Renamed, and two new blocks fit equally well.
            (
                [
                    base,
                    &[("U", "abc"), ("R", "abc")],
                    theirs,
                    &[("U", "abcs"), ("R", "abc")],
                ],
                Some("U.s"),
            ),
            // Nothing in common with the old block.
            (
                [base, &[("R", "xyz")], theirs, &[("R", "xyzs")]],
                Some("R.s"),
            ),
            // Two blocks of one name count as one.
            (
                [
                    &[("P", "a"), ("P", "b")],
                    &[("P", "ac"), ("P", "b")],
                    &[("P", "a"), ("P", "bs")],
                    &[("P", "ac"), ("P", "bs")],
                ],
                None,
            ),
            // The merge is one side: nothing else changed, or both did the same.
            ([base, base, theirs, theirs], None),
            ([base, theirs, theirs, theirs], None),
            // The merge is one side, and what the other added is lost.
            (
                [
                    base,
                    &[("U", "asbc"), ("P", "aq")],
                    &[("P", "asbc")],
                    &[("U", "asbc"), ("P", "aq")],
                ],
                Some("P.s"),
            ),
            // Lost, though the merge is neither side.
            (
                [
                    base,
                    &[("U", "asbc"), ("P", "aq")],
                    &[("P", "asbc"), ("Z", "z")],
                    &[("U", "asbc"), ("P", "aq"), ("Z", "z")],
                ],
                Some("P.s"),
            ),
            // One side removed a name, and the other the whole block.
            (
                [
                    &[("P", "abc"), ("Q", "ab")],
                    &[("P", "ab"), ("Q", "ab")],
                    &[("P", "abc")],
                    &[("P", "ab")],
                ],
                None,
            ),
            // Renamed, and the other side removed a field.
            (
                [
                    &[("P", "abc")],
                    &[("R", "abc")],
                    &[("P", "ab")],
                    &[("R", "ab")],
                ],
                None,
            ),
            // Renamed, and the other side renamed a field.
            (
                [
                    &[("P", "abc")],
                    &[("R", "abc")],
                    &[("P", "abz")],
                    &[("R", "abz")],
                ],
                None,
            ),
            // Both renamed it, and one removed a field.
            (
                [
                    &[("P", "abc")],
                    &[("R", "abc")],
                    &[("R", "ab")],
                    &[("R", "ab")],
                ],
                None,
            ),
            // Renamed, and nobody removed the field that is gone.
            (
                [
                    &[("P", "abc")],
                    &[("R", "abc")],
                    &[("P", "abcz")],
                    &[("R", "abz")],
                ],
                Some("R.c"),
            ),
            // Renamed with a new field, and that one is lost.
            (
                [
                    &[("P", "abc")],
                    &[("R", "abcs")],
                    &[("P", "ab")],
                    &[("R", "ab")],
                ],
                Some("R.s"),
            ),
            // Removed from a new block, while the old one is still there.
            (
                [
                    &[("P", "abc")],
                    &[("U", "abc"), ("P", "a")],
                    &[("P", "ab")],
                    &[("U", "ab"), ("P", "a")],
                ],
                Some("U.c"),
            ),
            // Removed, and two new blocks fit equally well.
            (
                [
                    &[("P", "abc")],
                    &[("U", "abc"), ("R", "abc")],
                    &[("P", "ab")],
                    &[("U", "ab"), ("R", "abc")],
                ],
                Some("U.c"),
            ),
            // Changed in a deleted block that fits less well than the renamed one.
            (
                [
                    &[("P", "abc"), ("Q", "ac")],
                    &[("R", "abc")],
                    &[("P", "abc"), ("Q", "a")],
                    &[("R", "ab")],
                ],
                Some("R.c"),
            ),
            (
                [
                    &[("P", "abc"), ("Q", "ax")],
                    &[("R", "abc")],
                    &[("P", "abc"), ("Q", "axs")],
                    &[("R", "abcs")],
                ],
                Some("R.s"),
            ),
        ];
        for (versions, want) in cases {
            let [base, ours, theirs, merged] = versions.map(text);
            for sides in [[&base, &ours, &theirs], [&base, &theirs, &ours]] {
                let got = added_twice(sides.map(String::as_str), &merged);
                assert_eq!(got.as_deref(), *want, "{sides:?} {merged:?}");
            }
        }

        // One version that can't be read.
        let ([base, ours, theirs, merged], _) = cases[0];
        for bad in 0..4 {
            let mut all = [base, ours, theirs, merged].map(text);
            all[bad].push_str("table X {\n}\n");
            let [base, ours, theirs, merged] = &all;
            assert_eq!(added_twice([base, ours, theirs], merged), None, "{bad}");
        }
    }
}
