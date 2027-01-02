//! A last look at a clean merge where git conflicts: is every line there as
//! often as the three versions allow?
//!
//! The wrong clean merges found one by one were mostly of one kind: a line that
//! a side deleted is back, or a line stands twice. This check counts lines and
//! knows nothing of the code, so it catches that kind whatever caused it. It
//! can only refuse a result: the caller then takes git's conflict.
//!
//! # The rule
//!
//! Lines are compared without any whitespace, so a side can reindent one. With
//! `n`, `o` and `t` the times a line stands in base, ours and theirs, the
//! result has it
//!
//! - at least `min(n, o) + min(n, t) - n` times: each side can take out only
//!   the copies that it deleted;
//! - at most `min(o, t)` times if no side has it more often than base, as
//!   nobody added one, else at most `o + t - n` times.
//!
//! A line that is in none of the three is not judged: the merge may join two
//! edits of one line. Nor is a short line ([`is_telling`]): `}` or `else:` can
//! belong to anything.
//!
//! A line that breaks the rule gets a second look, as three things change the
//! counts of a right merge:
//!
//! - A side takes out one copy and adds another elsewhere, such as the
//!   `return x;` of a function that it deleted and of one that it added. Its
//!   count says that it did nothing. So its copies are told apart by a diff with
//!   base: those that base has too, and those that it added ([`added`]).
//! - A side puts a line break elsewhere: `f(` and `a)` become `f(a)`. The line
//!   is then looked for in the whole text without whitespace
//!   ([`occurrences`]).
//! - A side writes an import in another way: `import zlib` becomes
//!   `import abc, zlib`. In Python, JavaScript and TypeScript, the side then
//!   counts as if it had the line still, when it imports the same names from
//!   the same modules ([`Imports`]).
//!
//! # What it can't see
//!
//! - A line that only one side added and that is missing. Such a line is often
//!   joined with the other side's edit, and a rule for it refused as many right
//!   merges as wrong ones.
//! - A line that one side changed and the other deleted, where the changed one
//!   stays (bug-yonk-merge-one-side-deletes-a-block): one side added it.
//! - A definition that one side deleted and the other renamed, where it stays:
//!   that is a definition deleted and another one added.
//! - Two lines for one import that only differ in how they are written, such as
//!   `import zlib` beside `import abc, zlib`, when no line breaks the rule.
//! - A deleted line that is the start of a longer one of that side: `import zlib`
//!   beside `import zlib as z`. That looks like a line break moved.
//! - A line in the wrong place, as when a member moves to another class and its
//!   edit stays behind (bug-yonk-merge-a-member-moved-to-another): the counts
//!   are right.

use super::import_edits::{names_of, Atom};
use super::{family, from_header};
use crate::line;
use crate::parse::parse_with_tree;
use crate::{Entity, EntityKind, Language};
use std::cell::OnceCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;

/// How often a line stands in base, ours, theirs and the result.
type Counts = [usize; 4];

/// Whether `merged`, a clean merge of `texts` (base, ours and theirs), has
/// every line as often as they allow. `entities` are those of each version.
pub(super) fn kept(
    lang: Language,
    texts: [&str; 3],
    entities: [&[Entity]; 3],
    merged: &str,
) -> bool {
    let [base, ours, theirs] = texts;
    let lines = flagged([base, ours, theirs, merged], str::trim);
    if lines.is_empty() {
        return true;
    }
    let definitions = [0, 1, 2].map(|i| Definitions::new(texts[i], entities[i]));
    // Parsed only for a line that would refuse the merge.
    let imports = OnceCell::new();
    let respelled = |line: &str, counts| {
        imports
            .get_or_init(|| Imports::of_all(lang, [base, ours, theirs, merged]))
            .as_ref()
            .is_some_and(|all| is_respelled(all, line, counts))
    };
    let squashed = [base, ours, theirs, merged].map(squash);
    allowed(texts, squashed, &definitions, lines, respelled)
}

/// A part of a file that is not code, such as a table, an object or a list
/// item: what a definition is for code.
pub(crate) struct Block {
    /// The same in each version that has the block.
    pub name: String,
    /// The numbers of its lines, and that of the line that names it.
    pub lines: Range<usize>,
    pub header: usize,
}

/// [`kept`] for a file that is not code, with the blocks that `blocks` finds in
/// a version. `bare` gives the part of a line that is compared, nothing for a
/// line that says nothing.
pub(crate) fn kept_in_blocks(
    texts: [&str; 3],
    merged: &str,
    bare: fn(&str) -> &str,
    blocks: impl Fn(&str) -> Vec<Block>,
) -> bool {
    let [base, ours, theirs] = texts;
    let lines = flagged([base, ours, theirs, merged], bare);
    if lines.is_empty() {
        return true;
    }
    // A list over several lines may end in a comma, and one on a line has none.
    let all = [base, ours, theirs, merged].map(squash);
    let squashed = all.map(|text| text.replace(",]", "]").replace(",}", "}"));
    let bare = texts.map(|text| {
        let lines = text.lines().map(bare);
        lines.flat_map(|l| [l, "\n"]).collect::<String>()
    });
    let found = texts.map(blocks);
    let definitions = [0, 1, 2].map(|i| Definitions::of_blocks(&bare[i], &found[i]));
    let bare = bare.each_ref().map(String::as_str);
    allowed(bare, squashed, &definitions, lines, |_, _| false)
}

/// The lines that stand in `texts` (base, ours, theirs and the result) in a way
/// that the plain counts don't allow. `bare` gives what of a line is compared.
fn flagged(texts: [&str; 4], bare: fn(&str) -> &str) -> HashMap<String, Counts> {
    let mut written: HashMap<&str, Counts> = HashMap::with_capacity(texts[0].len() / 32);
    for (i, text) in texts.into_iter().enumerate() {
        for line in text.lines() {
            written.entry(bare(line)).or_default()[i] += 1;
        }
    }
    // Most lines stand equally often in all four. Such a line adds the same to
    // both bounds and to the count, so it can be left out, unless the result
    // has a line of its own: that may be this one in another spacing.
    let own = written.values().any(|&[n, o, t, _]| n + o + t == 0);
    written.retain(|_, [n, o, t, m]| own || !(n == o && o == t && t == m));
    let mut lines: HashMap<String, Counts> = HashMap::new();
    for (line, counts) in written {
        let line = squash(line);
        if is_telling(&line) {
            let sum = lines.entry(line).or_default();
            for (sum, n) in sum.iter_mut().zip(counts) {
                *sum += n;
            }
        }
    }
    lines.retain(|_, counts| !is_allowed(*counts, [0, 0]));
    lines
}

/// The second look at the lines that [`flagged`] gives: whether each is allowed
/// after all. `squashed` are base, ours, theirs and the result without whitespace.
fn allowed(
    [base, ours, theirs]: [&str; 3],
    squashed: [String; 4],
    definitions: &[Definitions; 3],
    lines: HashMap<String, Counts>,
    respelled: impl Fn(&str, Counts) -> bool,
) -> bool {
    let [of_base, of_ours, of_theirs] = definitions;
    let sides = [
        added([base, ours], [of_base, of_ours], &lines),
        added([base, theirs], [of_base, of_theirs], &lines),
    ];
    lines.into_iter().all(|(line, counts)| {
        let added = [0, 1].map(|i| sides[i].get(&line).copied().unwrap_or(0));
        is_allowed(counts, added)
            || is_allowed(squashed.each_ref().map(|t| occurrences(t, &line)), added)
            || respelled(&line, counts)
    })
}

/// The import statements at the top level of one version.
struct Imports<'a> {
    /// Each one's lines without whitespace, and the names it binds.
    read: Vec<(Vec<String>, HashSet<Atom<'a>>)>,
    /// Those that [`names_of`] does not read, such as one with a comment.
    unread: Vec<&'a str>,
}

impl<'a> Imports<'a> {
    /// `None` for a language whose imports are not read here.
    fn of_all(lang: Language, texts: [&'a str; 4]) -> Option<[Self; 4]> {
        if !matches!(
            lang,
            Language::Python | Language::TypeScript | Language::Tsx | Language::JavaScript
        ) {
            return None;
        }
        let [b, o, t, m] = texts.map(|text| Self::of(lang, text));
        Some([b?, o?, t?, m?])
    }

    fn of(lang: Language, text: &'a str) -> Option<Self> {
        let parsed = parse_with_tree(lang, text).ok()?;
        let root = parsed.tree.root_node();
        let (mut read, mut unread) = (Vec::new(), Vec::new());
        for node in root.children(&mut root.walk()) {
            if !matches!(
                node.kind(),
                "import_statement" | "import_from_statement" | "future_import_statement"
            ) {
                continue;
            }
            let rest = text.get(node.end_byte()..)?;
            let end = node.end_byte() + rest.find('\n').map_or(rest.len(), |at| at + 1);
            let code = text.get(node.start_byte()..end)?;
            match names_of(lang, code) {
                Some(names) => read.push((code.lines().map(squash).collect(), names)),
                None => unread.push(code),
            }
        }
        Some(Self { read, unread })
    }

    fn count(&self, line: &str) -> usize {
        let lines = self.read.iter().flat_map(|(lines, _)| lines);
        lines.filter(|l| *l == line).count()
    }

    /// How many statements bind `name`. One that is not read may do so.
    fn binds(&self, name: &Atom) -> usize {
        let read = self.read.iter().filter(|(_, names)| names.contains(name));
        let unread = self.unread.iter().filter(|s| s.contains(name.0.local));
        read.count() + unread.count()
    }

    fn names(&self) -> impl Iterator<Item = &Atom<'a>> {
        self.read.iter().flat_map(|(_, names)| names)
    }
}

/// Whether `line` is one of an import statement and breaks the rule only
/// because a side wrote its import in another way. Each side that has it less
/// often than base must then import, from the same module, every name of the
/// statements that have it in the result. It need not import a name that base
/// doesn't have, as the other side added that, but it needs something from the
/// same module. The result may bind none of the names twice.
fn is_respelled(all: &[Imports; 4], line: &str, counts: Counts) -> bool {
    // Code can have the line too, such as `name,`. That is not judged here.
    if all.iter().zip(counts).any(|(i, n)| i.count(line) != n) {
        return false;
    }
    let [base, ours, theirs, merged] = all;
    let with_line = merged
        .read
        .iter()
        .filter(|(l, _)| l.iter().any(|l| l == line));
    let names: Vec<&Atom> = with_line.flat_map(|(_, names)| names).collect();
    if names.iter().any(|name| merged.binds(name) != 1) {
        return false;
    }
    let has = |side: &Imports, name: &Atom| {
        side.names().any(|n| n == name)
            || (base.names().all(|n| n.0.local != name.0.local)
                && side.names().any(|n| n.0.path == name.0.path))
    };
    let [n, mut o, mut t, m] = counts;
    for (side, count) in [(ours, &mut o), (theirs, &mut t)] {
        if *count < n {
            if !names.iter().all(|name| has(side, name)) {
                return false;
            }
            *count = n;
        }
    }
    is_allowed([n, o, t, m], [0, 0])
}

fn squash(text: &str) -> String {
    text.split_whitespace().collect()
}

/// How often `line` stands in `squashed`, a text without whitespace, also as a
/// part of a longer line or over several.
fn occurrences(squashed: &str, line: &str) -> usize {
    squashed.matches(line).count()
}

/// For each line in `asked`, how many of a side's copies are not one of base's.
/// `texts` and the definitions are those of base and of the side.
///
/// A copy that the diff pairs can be the side's own too: `return x;` stands in
/// most functions, and the diff pairs that of a new one with any of them. So a
/// copy in a definition that the side added, or that has the line more often
/// than in base, is its own if the definition that the paired one is in
///
/// - is still there with all its copies, or
/// - is gone, and the new definition's header took the place of its header. If
///   only the header was deleted, its lines may now seem to be in a new
///   definition above, but they are still base's, or
/// - gave the new one nothing that shows it ([`took_from`]). `if err != nil {`
///   and `return err` stand in many functions: a side may cut them from one and
///   write them in a new one, and no code moved.
fn added(
    texts: [&str; 2],
    [was, is]: [&Definitions; 2],
    asked: &HashMap<String, Counts>,
) -> HashMap<String, usize> {
    // Without closing braces and the like: with them, a line that only a `}`
    // passed would pair no more. Blank lines stay, to keep apart two changes.
    let lines = texts.map(|text| {
        let all = text.lines().map(squash).enumerate();
        all.filter(|(_, l)| l.is_empty() || l.contains(char::is_alphanumeric))
            .collect::<Vec<_>>()
    });
    let [base, side] = lines
        .each_ref()
        .map(|l| l.iter().flat_map(|(_, l)| [l, "\n"]).collect::<String>());
    let hunks = line::diff_hunks(&base, &side, line::DiffAlgorithm::Histogram);
    // Counted only for a side with such a copy.
    let in_base = OnceCell::new();
    // A definition that base has too gained a copy only if it has more.
    let gained = |new: &Definition, line: &str| {
        let before = was.named(new.name);
        before.map_or(true, |b| new.count(line) > b.count(line))
    };
    let own = |i: usize, j: usize| {
        let (Some((from, line)), Some((to, _))) = (lines[0].get(i), lines[1].get(j)) else {
            return false;
        };
        let (Some(old), Some(new)) = (was.around(*from), is.around(*to)) else {
            return false;
        };
        let before = was.named(new.name);
        if !gained(new, line) || before.is_some_and(|b| b.name == old.name) {
            return false;
        }
        let still = is.named(old.name);
        let whole = match still {
            Some(still) => still.count(line) >= old.count(line),
            None if before.is_some() => false,
            None => hunks.iter().any(|(a, b)| {
                lines[0][a.clone()].iter().any(|l| l.0 == old.header)
                    && lines[1][b.clone()].iter().any(|l| l.0 == new.header)
            }),
        };
        whole || !took_from(old, still, new, in_base.get_or_init(|| counts(&lines[0])))
    };
    let mut out: HashMap<String, usize> = HashMap::new();
    let mut add = |j: usize| {
        if let Some((_, line)) = lines[1].get(j) {
            *out.entry(line.clone()).or_default() += 1;
        }
    };
    let (mut i, mut j) = (0, 0);
    let [n, m] = [lines[0].len(), lines[1].len()];
    for (a, b) in hunks.iter().cloned().chain([(n..n, m..m)]) {
        // The lines up to the hunk are in both.
        while i < a.start {
            if lines[1].get(j).is_some_and(|l| asked.contains_key(&l.1)) && own(i, j) {
                add(j);
            }
            (i, j) = (i + 1, j + 1);
        }
        // A line in no definition is one that the side moved, if base has it.
        // So is one in a definition that has it as often as in base.
        let moved = |(at, line): &(usize, String)| {
            asked.contains_key(line) && !is.around(*at).is_some_and(|d| gained(d, line))
        };
        b.clone()
            .filter(|&j| lines[1].get(j).is_some_and(|l| !moved(l)))
            .for_each(&mut add);
        (i, j) = (a.end, b.end);
    }
    out
}

/// How often each of `lines` stands there.
fn counts(lines: &[(usize, String)]) -> HashMap<&str, usize> {
    let mut out = HashMap::new();
    for (_, line) in lines {
        *out.entry(line.as_str()).or_default() += 1;
    }
    out
}

/// Whether `new` seems to hold code of base's `old`, which the side has as
/// `still`. It does if it has a line that stands nowhere else in base, or if the
/// side only put its header in the middle of `old`: neither has a line then that
/// `old` didn't have.
fn took_from(
    old: &Definition,
    still: Option<&Definition>,
    new: &Definition,
    in_base: &HashMap<&str, usize>,
) -> bool {
    let of = |d: &Definition, from: usize| -> HashSet<String> {
        let lines = d.code.lines().skip(from).map(squash);
        lines.filter(|l| is_telling(l)).collect()
    };
    let was = of(old, 0);
    let below = of(new, (new.header + 1).saturating_sub(new.lines.start));
    let split = |still| below.is_subset(&was) && of(still, 0).is_subset(&was);
    still.is_some_and(split)
        || below
            .intersection(&was)
            .any(|l| in_base.get(l.as_str()) == Some(&old.count(l)))
}

/// A definition of one version.
struct Definition<'a> {
    name: &'a str,
    code: &'a str,
    /// The numbers of its lines, and that of the line that names it.
    lines: Range<usize>,
    header: usize,
}

impl Definition<'_> {
    fn count(&self, line: &str) -> usize {
        self.code.lines().filter(|l| squash(l) == line).count()
    }
}

/// The definitions of one version, the smallest first.
struct Definitions<'a> {
    all: Vec<Definition<'a>>,
    /// The first one of each name.
    names: HashMap<&'a str, usize>,
    /// For each line, the smallest one that has it.
    at: Vec<Option<usize>>,
}

impl<'a> Definitions<'a> {
    fn new(text: &'a str, entities: &'a [Entity]) -> Self {
        let ends: Vec<usize> = text.match_indices('\n').map(|(at, _)| at).collect();
        let line_of = |at: usize| ends.partition_point(|&end| end < at);
        let definition = |e: &'a Entity| {
            if matches!(e.kind, EntityKind::Interstitial | EntityKind::Import) {
                return None;
            }
            let code = text.get(e.span.clone())?;
            let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
            let name = family(&e.name).rsplit(|c| !word(c)).next()?;
            let above = code.len() - from_header(code, name).len();
            Some(Definition {
                name: &e.name,
                code,
                lines: line_of(e.span.start)..line_of(e.span.end) + 1,
                header: line_of(e.span.start + above),
            })
        };
        Self::of(entities.iter().filter_map(definition).collect())
    }

    fn of_blocks(text: &'a str, blocks: &'a [Block]) -> Self {
        let starts: Vec<usize> = std::iter::once(0)
            .chain(text.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        let start = |line: usize| starts.get(line).copied().unwrap_or(text.len());
        let definition = |b: &'a Block| {
            Some(Definition {
                name: &b.name,
                code: text.get(start(b.lines.start)..start(b.lines.end))?,
                lines: b.lines.clone(),
                header: b.header,
            })
        };
        Self::of(blocks.iter().filter_map(definition).collect())
    }

    fn of(mut all: Vec<Definition<'a>>) -> Self {
        all.sort_by_key(|d| d.code.len());
        let mut names = HashMap::with_capacity(all.len());
        let end = all.iter().map(|d| d.lines.end).max().unwrap_or(0);
        let mut at = vec![None; end];
        for (i, d) in all.iter().enumerate().rev() {
            names.insert(d.name, i);
            if let Some(lines) = at.get_mut(d.lines.clone()) {
                lines.fill(Some(i));
            }
        }
        Self { all, names, at }
    }

    /// The smallest one that has the line with this number.
    fn around(&self, line: usize) -> Option<&Definition<'a>> {
        self.all.get((*self.at.get(line)?)?)
    }

    fn named(&self, name: &str) -> Option<&Definition<'a>> {
        self.all.get(*self.names.get(name)?)
    }
}

/// Whether `line`, without whitespace, is long enough to say what it is.
fn is_telling(line: &str) -> bool {
    line.chars().nth(5).is_some()
        && line
            .chars()
            .filter(|c| c.is_alphanumeric())
            .nth(2)
            .is_some()
}

/// The rule. Of ours' and theirs' copies, `added` are known not to be base's.
fn is_allowed([n, o, t, merged]: Counts, added: [usize; 2]) -> bool {
    if n + o + t == 0 {
        return true;
    }
    let (o, t) = (o.saturating_sub(added[0]), t.saturating_sub(added[1]));
    let least = (n.min(o) + n.min(t)).saturating_sub(n);
    let most = if o <= n && t <= n {
        o.min(t)
    } else {
        (o + t).saturating_sub(n)
    };
    (least..=most + added[0] + added[1]).contains(&merged)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANG: Language = Language::JavaScript;

    #[test]
    fn a_line_stands_as_often_as_the_versions_allow() {
        // Base, ours, theirs, and the counts allowed in the result.
        for (versions, allowed) in [
            ([1, 1, 1], 1..=1),
            ([1, 0, 1], 0..=0),
            ([1, 0, 0], 0..=0),
            ([0, 1, 0], 0..=1),
            // Both added it: once for both, or once for each.
            ([0, 1, 1], 0..=2),
            ([1, 2, 1], 1..=2),
            ([1, 2, 2], 1..=3),
            // One added a copy, the other deleted the one there was.
            ([1, 2, 0], 0..=1),
            // Each deleted a copy, the same one or not.
            ([2, 1, 1], 0..=1),
            ([3, 2, 2], 1..=2),
            ([3, 3, 1], 1..=1),
        ] {
            let [n, o, t] = versions;
            for merged in 0..5 {
                let got = is_allowed([n, o, t, merged], [0, 0]);
                assert_eq!(got, allowed.contains(&merged), "{versions:?} {merged}");
            }
        }
        assert!(is_allowed([0, 0, 0, 2], [0, 0]), "a line the merge made");
    }

    #[test]
    fn lines_are_compared_without_whitespace_and_short_ones_not_at_all() {
        let base = "a = one(1)\n";
        for (merged, want) in [
            ("a = one(1)\n", true),
            ("\t\ta=one( 1 )\r\n", true),
            ("", false),
            ("a = one(1)\na=one(1)\n", false),
            ("a = one(1)\n}\n}\nelse:\n", true),
        ] {
            assert_eq!(kept(LANG, [base; 3], [&[]; 3], merged), want, "{merged:?}");
        }
        let respelled = ["a = one(1)\nb = two(2)\n"; 3];
        assert!(!kept(
            LANG,
            respelled,
            [&[]; 3],
            "a = one(1)\nb = two(2)\nb=two(2)\n"
        ));
        for (line, want) in [
            ("});", false),
            ("else:", false),
            ("x += 1", false),
            ("x += 100", true),
            ("})]);}", false),
            ("/* ---- */", false),
            ("ключ=1", true),
        ] {
            let line = squash(line);
            assert_eq!(is_telling(&line), want, "{line}");
        }
    }

    /// Both take `check(it);` out of one place, and ours puts it in another:
    /// its count says that it kept the line.
    #[test]
    fn a_copy_that_a_side_added_is_not_base_s() {
        let base = "fn a() {\n  one();\n}\nfn b() {\n  half();\n  check(it);\n  two();\n}\n";
        let whole = |text: &str| {
            let second = text.find("fn b").unwrap();
            [("a", 0..second), ("b", second..text.len())].map(|(name, span)| Entity {
                kind: EntityKind::Function,
                name: name.to_owned(),
                span,
            })
        };
        let check = |ours: &str, theirs: &str| {
            let all = [base, ours, theirs].map(whole);
            kept(
                LANG,
                [base, ours, theirs],
                all.each_ref().map(|e| &e[..]),
                ours,
            )
        };
        let theirs = base.replace("  check(it);\n", "");
        let ours = theirs.replace("  one();\n", "  one();\n  check(it);\n");
        assert!(check(&ours, &theirs));
        // Ours has it where base has it, so theirs deleted this one.
        let ours = base.replace("  one();\n", "  one();\n  zero();\n");
        assert!(!check(&ours, &theirs));
        // Another indentation doesn't make it ours' own.
        assert!(!check(&ours.replace("  check", "\tcheck"), &theirs));
        // Nor does a move to where no definition is.
        let moved = format!("check(it);\n{theirs}");
        assert!(!kept(LANG, [base, &moved, &theirs], [&[]; 3], &moved));
    }

    #[test]
    fn a_line_break_in_another_place_is_no_change() {
        let base = "const total = sum(\n  first,\n);\n";
        let joined = "const total = sum(first,);\n";
        assert!(kept(LANG, [base, base, joined], [&[]; 3], base));
        assert!(!kept(
            LANG,
            [base, base, "const all = 1;\n"],
            [&[]; 3],
            base
        ));
    }

    /// Base, a side that no longer has base's line, the merged text. The other
    /// side is base's text, and the line is back in the result.
    #[test]
    #[rustfmt::skip]
    fn an_import_in_another_spelling_is_not_deleted() {
        const PY: Language = Language::Python;
        const TS: Language = Language::TypeScript;
        let list = "from typing import (\n    Final,\n    Union,\n)\n";
        let cases = [
            (PY, "import zlib\n", "import abc, zlib\n", "import zlib\nimport abc\n", true),
            (PY, "import zlib\n", "import abc\n", "import zlib\nimport abc\n", false),
            // Another name, another module, or only a part of the names.
            (PY, "import zlib\n", "import xz as zlib\n", "import zlib\n", false),
            (PY, "from a import Row\n", "from b import Row, C\n", "from a import Row\n", false),
            (PY, "from a import B, C\n", "from a import B\n", "from a import B, C\n", false),
            // Doubled, as one line or in two spellings.
            (PY, "import zlib\n", "import abc, zlib\n", "import zlib\nimport zlib\n", false),
            (PY, "import zlib\n", "import abc, zlib\n", "import zlib\nimport abc, zlib\n", false),
            (PY, "import zlib\n", "import abc, zlib\n", "import zlib\nimport abc, zlib  # all\n", false),
            // A list over several lines.
            (PY, list, "from typing import Final, Union\n", list, true),
            (PY, list, "from typing import Final\n", list, false),
            // `Ab,` is too short to count, but not the lines beside it.
            (PY, "from m import (\n    Ab,\n    Cd,\n)\n", "from m import Cd\n", "from m import (\n    Ab,\n    Cd,\n)\n", false),
            (TS, "import { a } from './m';\n", "import { a, b } from './m';\n", "import { a } from './m';\n", true),
            (TS, "import { a } from './m';\n", "import { a } from './n';\n", "import { a } from './m';\n", false),
            (TS, "import { a } from './m';\n", "import type { a } from './m';\n", "import { a } from './m';\n", false),
            // It binds no name, so nothing says that it is there still.
            (TS, "import './site.css';\n", "import { a } from './m';\n", "import './site.css';\n", false),
            // Code has the same line.
            (TS, "import {\n  first,\n} from './m';\nf({\n  first,\n});\n", "import { first } from './m';\nf({});\n", "import {\n  first,\n} from './m';\nf({\n  first,\n});\n", false),
            (Language::Go, "package p\n\nimport \"fmt\"\n", "package p\n\nimport (\n\t\"fmt\"\n)\n", "package p\n\nimport \"fmt\"\n", false),
        ];
        for (lang, base, side, merged, want) in cases {
            for texts in [[base, side, base], [base, base, side]] {
                let got = kept(lang, texts, [&[]; 3], merged);
                assert_eq!(got, want, "{texts:?} {merged}");
            }
        }
        // Each side wrote it in its own way, or one of them deleted it.
        let [base, ours] = ["import zlib\n", "import abc, zlib\n"];
        for (theirs, want) in [("import json, zlib\n", true), ("import json\n", false)] {
            let texts = [base, ours, theirs];
            assert_eq!(kept(PY, texts, [&[]; 3], base), want, "{theirs}");
        }
    }

    /// Theirs put another name in the list that ours took out of its lines.
    #[test]
    fn a_name_that_base_lacks_needs_only_its_module() {
        let base = "from typing import (\n    Final,\n)\n";
        let theirs = "from typing import (\n    Final,\n    Union,\n)\n";
        for (ours, want) in [
            ("from typing import Final\n", true),
            ("from types import Space\n", false),
        ] {
            let texts = [base, ours, theirs];
            let got = kept(Language::Python, texts, [&[]; 3], theirs);
            assert_eq!(got, want, "{ours}");
        }
    }
}
