//! 3-way merge of TOML lockfiles made of `[[package]]` blocks: `Cargo.lock`,
//! `uv.lock` and `poetry.lock`.
//!
//! A block runs from a `[[package]]` line through its `[package.*]`
//! subtables. Its key is the package's `name`, `version` and `source` (for
//! `poetry.lock`, the `[package.source]` subtable). Everything before the
//! first block (`version = 4`, uv's `[manifest]`) is the preamble; a
//! trailing non-package table (poetry's `[metadata]`) is the postamble. The
//! blocks merge as described in `structured::blocks`, with the array sub-merge
//! on, so a crate that gained a different dependency on each side merges, as
//! does a package that gained files on each side (uv's `wheels` and poetry's
//! `files` merge by file name) and one whose `[package.dependencies]` entries
//! changed for a different dependency on each side (poetry),
//! and grouped by name, so a package (or the project itself) moved to a
//! different version on each side is a conflict, not two packages.
//! So is a package that one side renamed and that the other side deleted or
//! renamed too: one with the same hash, or with the same version and a
//! dependency in common where there are no hashes. A side that deleted a
//! package only in part, so that its last lines stand under the package above
//! it, is [`Structured::Unsupported`].
//!
//! Blocks are written sorted by name, then version (compared piece by
//! piece, numbers as numbers), then source, as Cargo, uv and Poetry write
//! them; an input not in that order is [`Structured::Unsupported`].
//!
//! The merged file is also checked for dependency references the merge
//! broke: for `Cargo.lock` and `uv.lock`, a block's dependency that named
//! exactly one package on the side it came from, but names none or several
//! in the result (one side removed the package another side's new block
//! needs, or both sides added a version so a bare name became ambiguous), is
//! a [`Structured::Conflict`]. `poetry.lock` dependencies (the keys of
//! `[package.dependencies]`) name a package by its PEP 503 normalized name
//! and a version constraint, so one names a package when a block of that
//! name exists: a dependency with a block on the side it came from but none
//! in the result is a conflict. One with no block on either side (an
//! optional or marker-excluded dependency Poetry did not lock) is not.
//!
//! A registry package bumped to a different version on each side (one
//! block per side, each moved away from the one base block) takes the whole
//! block of the side [`bump::pick_higher`] names: PEP 440 for `uv.lock` and
//! `poetry.lock`, semver for `Cargo.lock`. Only when nothing about it is
//! uncertain: same registry source on all three, no in-block
//! `resolution-markers` change, each side's checksum or file names match
//! its own version, and the losing side added or rewrote no reference to
//! the package (a dependent resolved against the losing version). The
//! dangling-reference check then runs against the unrewritten sides, so a
//! dependency still pinning the dropped version is a conflict again.
//!
//! uv sorts a project's `requires-dist` by name and then by its own rules
//! (`specifier` before `marker` for one name), which the shared array
//! sub-merge does not take. A `uv.lock` project block that it refuses is
//! merged here instead (`settle`): `requires-dist` by name, all of a
//! name's lines from one side, and the rest of the block by the sub-merge.
//! That needs more to hold than the sub-merge asks for: the preambles are
//! equal, no requirement changed on one side is for a package that the other
//! side locked differently, and everything the merged block names has a
//! block in the result.

use super::blocks::{self, Block, Doc, Failure, Part};
use super::bump::{self, Scheme, Side};
use super::{toml_moved, Structured};
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};

/// Which tool wrote the lockfile.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    /// `Cargo.lock`.
    Cargo,
    /// `uv.lock`.
    Uv,
    /// `poetry.lock`.
    Poetry,
}

/// A package's identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Key<'a> {
    name: &'a str,
    version: &'a str,
    /// The `source` value with any quotes removed, or poetry's
    /// `[package.source]` body; `""` if none.
    source: &'a str,
}

/// Merge three versions of a TOML lockfile. See the module docs.
pub fn merge<'a>(flavor: Flavor, base: &'a str, ours: &'a str, theirs: &'a str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (
        parse(base, flavor),
        parse(ours, flavor),
        parse(theirs, flavor),
    ) else {
        return Structured::Unsupported;
    };
    let bumps = match resolve_bumps(flavor, &b, &o, &t) {
        Ok(bumps) => bumps,
        Err(name) => return Structured::conflict_on(&format!("package.{name}")),
    };
    let (o2, t2);
    let (mo, mt) = if bumps.is_empty() {
        (&o, &t)
    } else {
        o2 = rewrite(&o, &t, Side::Ours, &bumps);
        t2 = rewrite(&t, &o, Side::Theirs, &bumps);
        (&o2, &t2)
    };
    let settled = if flavor == Flavor::Uv {
        settle(&b, &o, &t, mo, mt)
    } else {
        Vec::new()
    };
    let (o3, t3);
    let (mo, mt) = if settled.is_empty() {
        (mo, mt)
    } else {
        o3 = with_settled(mo, &settled);
        t3 = with_settled(mt, &settled);
        (&o3, &t3)
    };
    let text = match blocks::merge(&b, mo, mt, order, |k: &Key<'_>| Some(k.name), true) {
        Ok(text) => text,
        Err(Failure::Unsupported) => return Structured::Unsupported,
        Err(Failure::Conflict(Part::Block(k))) => {
            return Structured::conflict_on(&format!("package.{}", k.name))
        }
        Err(Failure::Conflict(Part::Pre)) => return Structured::conflict_on("(preamble)"),
        Err(Failure::Conflict(Part::Post)) => {
            return Structured::conflict_on(table_name(o.post).unwrap_or("(postamble)"))
        }
    };
    let Some(m) = parse(&text, flavor) else {
        return Structured::unnamed_conflict();
    };
    if let Some(name) = breaks_refs(flavor, &m, &o, &t) {
        return Structured::conflict_on(&format!("package.{name}"));
    }
    if let Some(name) = unlocked(&m, &settled) {
        return Structured::conflict_on(&format!("package.{name}"));
    }
    if let Some(name) = renamed_and_gone(&b, &o, &t) {
        return Structured::conflict_on(&format!("package.{name}"));
    }
    // A `[[package]]` line that a side deleted or renamed leaves its keys
    // outside the blocks.
    let outside = |d: &Doc<'_, Key<'_>>| d.pre != b.pre || d.post != b.post;
    if (outside(&o) || outside(&t)) && toml_moved::moved_and_gone(base, ours, theirs) {
        return Structured::unnamed_conflict();
    }
    if cut_in_part(&b, &o) || cut_in_part(&b, &t) {
        return Structured::Unsupported;
    }
    Structured::Clean(text)
}

/// Whether `side` deleted the first lines of a package but not its last ones.
/// Those then belong to what stands above them, where the other side's changes
/// to the package don't meet them.
fn cut_in_part(b: &Doc<'_, Key<'_>>, side: &Doc<'_, Key<'_>>) -> bool {
    let mut at: HashMap<Key<'_>, usize> = HashMap::with_capacity(b.blocks.len());
    at.extend(b.blocks.iter().enumerate().map(|(i, p)| (p.key, i)));
    if side.pre == b.pre
        && b.blocks
            .iter()
            .zip(&side.blocks)
            .all(|(x, y)| x.key == y.key)
    {
        return false;
    }
    let names = singles(b);
    // What ends above the next package that base has too: its text in base and
    // on this side, and the index of the package after it in base.
    let mut above = (b.pre, side.pre, 0);
    let places = side.blocks.iter().filter_map(|p| {
        let i = at.get(&p.key).copied();
        let i = i.or_else(|| names.get(p.key.name).copied().flatten())?;
        Some((i, b.blocks[i].text, p.text))
    });
    for (i, was, is) in places.chain([(b.blocks.len(), "", "")]) {
        if i > above.2 && ends_as(above.0, above.1, b.blocks[i - 1].text) {
            return true;
        }
        above = (was, is, i + 1);
    }
    false
}

/// Whether `is` is the start of `was` and then the last lines of `gone`, the
/// package below it. Not when those read as a change to the dependencies of
/// `was`: its first ones, or other items in the same array or table.
fn ends_as(was: &str, is: &str, gone: &str) -> bool {
    if was == is {
        return false;
    }
    // The blank line below a package is not in its text.
    let was_lines = was.split_inclusive('\n').chain(["\n"]);
    let kept = was_lines
        .zip(is.split_inclusive('\n'))
        .take_while(|(x, y)| x == y)
        .map(|(_, y)| y.len())
        .sum();
    let (head, rest) = is.split_at(kept);
    let rest = rest.trim_end_matches('\n');
    if rest.is_empty() {
        return false;
    }
    let gone_head = match gone.trim_end_matches('\n').strip_suffix(rest) {
        Some(h) if h.ends_with('\n') => h,
        _ => return false,
    };
    // Above the first package, nothing is a dependency.
    if !head.starts_with("[[package]]\n") {
        return true;
    }
    let first = rest.lines().next().unwrap_or("");
    let last = head.lines().next_back().unwrap_or("");
    fn table(text: &str) -> Option<&str> {
        text.lines().rfind(|l| l.starts_with('['))
    }
    let reads_as_dependencies = if first.starts_with("[package.") {
        !head.lines().any(|l| l == first)
    } else if last.is_empty() {
        false
    } else if first == "dependencies = [" {
        !head.lines().any(|l| l.starts_with("dependencies = "))
    } else if first.starts_with([' ', ']']) {
        last.starts_with(' ') || last.ends_with('[')
    } else {
        let t = table(head);
        t != Some("[[package]]") && t == table(gone_head)
    };
    !reads_as_dependencies
}

/// A base package that one side renamed and that the other side deleted or
/// gave another name. To the block merge the old name is gone and the new one
/// added, so a deleted package would stay and one that both sides renamed
/// would stand twice.
fn renamed_and_gone<'a>(
    b: &Doc<'a, Key<'a>>,
    o: &Doc<'_, Key<'_>>,
    t: &Doc<'_, Key<'_>>,
) -> Option<&'a str> {
    fn names<'n>(d: &Doc<'n, Key<'n>>) -> HashSet<&'n str> {
        d.blocks.iter().map(|p| p.key.name).collect()
    }
    let (in_o, in_t) = (names(o), names(t));
    let mut gone = b
        .blocks
        .iter()
        .filter(|p| !in_o.contains(p.key.name) && !in_t.contains(p.key.name))
        .peekable();
    gone.peek()?;
    let in_b = names(b);
    // What the packages that only one side adds can be known by.
    let mut added = HashSet::new();
    for (side, other) in [(o, &in_t), (t, &in_o)] {
        let new = |name: &str| !in_b.contains(name) && !other.contains(name);
        for p in side.blocks.iter().filter(|p| new(p.key.name)) {
            added.extend(marks(p));
        }
    }
    gone.find(|p| marks(p).iter().any(|m| added.contains(m)))
        .map(|p| p.key.name)
}

/// What a package is known by when its name changes.
#[derive(PartialEq, Eq, Hash)]
enum Mark<'a> {
    /// Its text before and after its `name` line.
    Nameless(&'a str, &'a str),
    /// The hash of one of its files.
    Hash(&'a str),
    /// Without any hash (a workspace member): its version and a dependency.
    Dependency(&'a str, &'a str),
}

fn marks<'a>(p: &Block<'a, Key<'a>>) -> Vec<Mark<'a>> {
    let mut out: Vec<Mark<'a>> = p
        .text
        .lines()
        .filter_map(|l| {
            let (_, hash) = l
                .split_once("checksum = \"")
                .or_else(|| l.split_once("sha256:"))?;
            hash.split('"').next().map(Mark::Hash)
        })
        .collect();
    if out.is_empty() {
        let items = p.text.lines().filter(|l| l.starts_with(' '));
        out.extend(items.map(|l| Mark::Dependency(p.key.version, l.trim())));
    }
    if let Some((head, rest)) = p.text.split_once("\nname = ") {
        out.extend(rest.split_once('\n').map(|(_, r)| Mark::Nameless(head, r)));
    }
    out
}

/// A package bumped on both sides, resolved to the higher side's block.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bump {
    /// The side whose block is dropped.
    loser: Side,
    /// The block's index in the losing side's blocks.
    loser_at: usize,
    /// The block's index in the winning side's blocks.
    winner_at: usize,
}

/// Name to the index of its one block, or `None` when it has several.
fn singles<'a>(d: &Doc<'a, Key<'a>>) -> HashMap<&'a str, Option<usize>> {
    let mut m = HashMap::with_capacity(d.blocks.len());
    for (i, b) in d.blocks.iter().enumerate() {
        m.entry(b.key.name)
            .and_modify(|v| *v = None)
            .or_insert(Some(i));
    }
    m
}

/// The packages bumped to two different versions, one block per side, that
/// can take the higher side's block with nothing uncertain. See the module
/// docs.
/// A deletion opposed by a replacement returns the conflicting name.
fn resolve_bumps<'a>(
    flavor: Flavor,
    b: &Doc<'a, Key<'a>>,
    o: &Doc<'a, Key<'a>>,
    t: &Doc<'a, Key<'a>>,
) -> Result<Vec<Bump>, &'a str> {
    let scheme = match flavor {
        Flavor::Cargo => Scheme::Semver,
        Flavor::Uv | Flavor::Poetry => Scheme::Pep440,
    };
    let (sb, so, st) = (singles(b), singles(o), singles(t));
    let mut out = Vec::new();
    let mut base_text: Option<HashMap<Key<'a>, &'a str>> = None;
    // Use file order so the first conflict is deterministic.
    for bb in &b.blocks {
        let name = bb.key.name;
        // A replacement deletes the old keys and adds new ones. Merging
        // keys independently would silently undo the other side's deletion.
        let keys = |d: &Doc<'a, Key<'a>>| -> Vec<Key<'a>> {
            let mut v: Vec<Key<'a>> = d
                .blocks
                .iter()
                .filter(|x| x.key.name == name)
                .map(|x| x.key)
                .collect();
            v.sort_by_key(|k| (k.version, k.source));
            v
        };
        let gone = |side: &Doc<'a, Key<'a>>, other: &Doc<'a, Key<'a>>| {
            let k = keys(other);
            !side.blocks.iter().any(|x| x.key.name == name) && !k.is_empty() && k != keys(b)
        };
        if gone(o, t) || gone(t, o) {
            return Err(name);
        }
        if sb[name].is_none() {
            continue;
        }
        let (oi, ti) = match (so.get(name), st.get(name)) {
            (Some(Some(i)), Some(Some(j))) => (i, j),
            _ => continue,
        };
        let (ob, tb) = (&o.blocks[*oi], &t.blocks[*ti]);
        let (kb, ko, kt) = (bb.key, ob.key, tb.key);
        if ko.version == kb.version
            || kt.version == kb.version
            || ko.source != kb.source
            || kt.source != kb.source
            || !registry(flavor, kb.source)
            || markers(ob.text) != markers(bb.text)
            || markers(tb.text) != markers(bb.text)
            || !consistent(flavor, bb.text, ob.text, kb.version, ko.version)
            || !consistent(flavor, bb.text, tb.text, kb.version, kt.version)
        {
            continue;
        }
        let Some(winner) = bump::pick_higher(kb.version, ko.version, kt.version, scheme) else {
            continue;
        };
        let (loser, loser_doc, loser_at, winner_at) = match winner {
            Side::Ours => (Side::Theirs, t, *ti, *oi),
            Side::Theirs => (Side::Ours, o, *oi, *ti),
        };
        let bm =
            base_text.get_or_insert_with(|| b.blocks.iter().map(|x| (x.key, x.text)).collect());
        if new_reference(flavor, bm, loser_doc, loser_at, name) {
            continue;
        }
        out.push(Bump {
            loser,
            loser_at,
            winner_at,
        });
        bump::record(name, ko.version, kt.version, winner);
    }
    Ok(out)
}

/// `d` (the `side` of the merge) with each block it lost replaced by the
/// winning block from `other`.
fn rewrite<'a>(
    d: &Doc<'a, Key<'a>>,
    other: &Doc<'a, Key<'a>>,
    side: Side,
    bumps: &[Bump],
) -> Doc<'a, Key<'a>> {
    let mut blocks: Vec<Block<'a, Key<'a>>> = d
        .blocks
        .iter()
        .map(|x| Block {
            key: x.key,
            text: x.text,
        })
        .collect();
    for bump in bumps.iter().filter(|x| x.loser == side) {
        let w = &other.blocks[bump.winner_at];
        blocks[bump.loser_at] = Block {
            key: w.key,
            text: w.text,
        };
    }
    Doc {
        pre: d.pre,
        blocks,
        post: d.post,
    }
}

/// The start of a project's `requires-dist` array, one item per line.
const REQUIRES: &str = "\n[package.metadata]\nrequires-dist = [\n";

/// A `requires-dist` name and all of its lines, which are consecutive.
type Run<'a> = (&'a str, &'a str);

/// A uv block cut around the items of its `requires-dist`: the text through
/// [`REQUIRES`], the items by name, and the rest from the closing `]`.
/// `None` unless the array looks as uv writes it: one item per line, sorted
/// by name.
fn cut_requires(block: &str) -> Option<(&str, Vec<Run<'_>>, &str)> {
    const OPEN: &str = "{ name = \"";
    let start = block.find(REQUIRES)? + REQUIRES.len();
    let (before, body) = (block.get(..start)?, block.get(start..)?);
    if body.contains(REQUIRES) {
        return None;
    }
    let mut runs: Vec<Run<'_>> = Vec::new();
    // Where the last run starts, and where the next line does.
    let (mut run_at, mut at) = (0, 0);
    for line in body.split_inclusive('\n') {
        if line == "]\n" {
            return Some((before, runs, body.get(at..)?));
        }
        let (name, _) = line
            .strip_prefix("    ")?
            .strip_prefix(OPEN)?
            .split_once('"')?;
        if name.is_empty() || !line.ends_with(" },\n") || line.matches(OPEN).count() != 1 {
            return None;
        }
        let end = at + line.len();
        match runs.last_mut() {
            Some((last, _)) if *last > name => return None,
            Some((last, text)) if *last == name => *text = body.get(run_at..end)?,
            _ => {
                run_at = at;
                runs.push((name, line));
            }
        }
        at = end;
    }
    None
}

/// 3-way merge of `requires-dist` by name. `None` if both sides changed a
/// name differently (removing it counts), or if nothing is left.
fn merge_requires(b: &[Run<'_>], o: &[Run<'_>], t: &[Run<'_>]) -> Option<String> {
    let mut by_name: BTreeMap<&str, [Option<&str>; 3]> = BTreeMap::new();
    for (side, runs) in [b, o, t].into_iter().enumerate() {
        for &(name, text) in runs {
            by_name.entry(name).or_default()[side] = Some(text);
        }
    }
    let mut out = String::new();
    for [b, o, t] in by_name.into_values() {
        let text = if o == t || t == b {
            o
        } else if o == b {
            t
        } else {
            return None;
        };
        out.push_str(text.unwrap_or_default());
    }
    (!out.is_empty()).then_some(out)
}

/// The text of the block with this key. `d` is in [`order`], or the merge is
/// unsupported anyway.
fn block_text<'a>(d: &Doc<'a, Key<'a>>, key: &Key<'_>) -> Option<&'a str> {
    let i = d.blocks.binary_search_by(|x| order(&x.key, key)).ok()?;
    d.blocks.get(i).map(|x| x.text)
}

/// The uv project blocks changed on both sides that only [`merge_project`]
/// merges, with their merged text. `mo` and `mt` are `o` and `t` after the
/// bump rewrite. A block left out is a conflict in [`blocks::merge`].
fn settle<'a>(
    b: &Doc<'a, Key<'a>>,
    o: &Doc<'a, Key<'a>>,
    t: &Doc<'a, Key<'a>>,
    mo: &Doc<'a, Key<'a>>,
    mt: &Doc<'a, Key<'a>>,
) -> Vec<(Key<'a>, String)> {
    // Different Python versions or resolution markers.
    if o.pre != t.pre {
        return Vec::new();
    }
    let mut out = Vec::new();
    for bb in &b.blocks {
        if registry(Flavor::Uv, bb.key.source) {
            continue;
        }
        let (Some(ot), Some(tt)) = (block_text(mo, &bb.key), block_text(mt, &bb.key)) else {
            continue;
        };
        if ot == tt
            || ot == bb.text
            || tt == bb.text
            || blocks::merge_segments(bb.text, ot, tt).is_some()
            || relocked(b, t, o, &changed_requirements(bb.text, ot))
            || relocked(b, o, t, &changed_requirements(bb.text, tt))
        {
            continue;
        }
        if let Some(text) = merge_project(bb.text, ot, tt) {
            out.push((bb.key, text));
        }
    }
    out
}

/// Merge a project block with `requires-dist` merged by name and everything
/// else by [`blocks::merge_segments`].
fn merge_project(b: &str, o: &str, t: &str) -> Option<String> {
    let (b0, rb, b1) = cut_requires(b)?;
    let (o0, ro, o1) = cut_requires(o)?;
    let (t0, rt, t1) = cut_requires(t)?;
    let runs = merge_requires(&rb, &ro, &rt)?;
    let mut text =
        blocks::merge_segments(&[b0, b1].concat(), &[o0, o1].concat(), &[t0, t1].concat())?;
    let at = text.find(REQUIRES)? + REQUIRES.len();
    text.insert_str(at, &runs);
    Some(text)
}

/// The lines of a uv block's `[package.metadata]` and
/// `[package.metadata.requires-dev]` tables.
fn metadata_lines(block: &str) -> impl Iterator<Item = &str> {
    let mut inside = false;
    block.lines().filter(move |l| {
        if l.starts_with('[') {
            inside = matches!(*l, "[package.metadata]" | "[package.metadata.requires-dev]");
            return false;
        }
        inside
    })
}

/// The packages whose items in some metadata array are not the same in both
/// versions of a block.
fn changed_requirements<'a>(base: &'a str, side: &'a str) -> HashSet<&'a str> {
    // Array and package name to its items.
    let items = |block: &'a str| {
        let mut m: HashMap<(&'a str, &'a str), Vec<&'a str>> = HashMap::new();
        let mut head = "";
        for l in metadata_lines(block) {
            if l.starts_with(' ') {
                m.entry((head, blocks::item_name(l))).or_default().push(l);
            } else {
                head = l;
            }
        }
        m
    };
    let (old, new) = (items(base), items(side));
    old.keys()
        .chain(new.keys())
        .filter(|k| old.get(*k) != new.get(*k))
        .map(|k| k.1)
        .collect()
}

/// `other` locks one of `names` differently from both base and `side`, which
/// changed the requirements on them: `side`'s range was never resolved
/// against that version.
fn relocked(
    b: &Doc<'_, Key<'_>>,
    other: &Doc<'_, Key<'_>>,
    side: &Doc<'_, Key<'_>>,
    names: &HashSet<&str>,
) -> bool {
    names.iter().any(|&name| {
        let same = |d: &Doc<'_, Key<'_>>| {
            fn keys<'d, 'a>(
                d: &'d Doc<'a, Key<'a>>,
                name: &'d str,
            ) -> impl Iterator<Item = Key<'a>> + 'd {
                d.blocks
                    .iter()
                    .map(|x| x.key)
                    .filter(move |k| k.name == name)
            }
            keys(d, name).eq(keys(other, name))
        };
        !same(b) && !same(side)
    })
}

/// `d` with the text of each settled block replaced.
fn with_settled<'a>(d: &Doc<'a, Key<'a>>, settled: &'a [(Key<'a>, String)]) -> Doc<'a, Key<'a>> {
    let blocks = d.blocks.iter().map(|x| Block {
        key: x.key,
        text: settled
            .iter()
            .find(|(k, _)| *k == x.key)
            .map_or(x.text, |(_, text)| text),
    });
    Doc {
        pre: d.pre,
        blocks: blocks.collect(),
        post: d.post,
    }
}

/// The first settled block in the merged file `m` that names a package
/// without a block, as a dependency or in its metadata. Unlike
/// [`breaks_refs`], a name that had no block on either side counts too.
fn unlocked<'a>(m: &Doc<'a, Key<'a>>, settled: &[(Key<'_>, String)]) -> Option<&'a str> {
    if settled.is_empty() {
        return None;
    }
    let idx = index(Flavor::Uv, m);
    let blk = m.blocks.iter().find(|blk| {
        settled.iter().any(|(k, _)| *k == blk.key)
            && (refs(Flavor::Uv, blk.text)
                .iter()
                .any(|r| !resolves(Flavor::Uv, &idx, r))
                || metadata_lines(blk.text)
                    // An array of one item can be on one line.
                    .flat_map(|l| l.split("{ name = \"").skip(1))
                    .filter_map(|rest| rest.split('"').next())
                    .any(|name| !idx.contains_key(name)))
    })?;
    Some(blk.key.name)
}

/// A package index source: Cargo's `registry+` or `sparse+`, uv's
/// `{ registry = ... }`, poetry's default (no `[package.source]`).
fn registry(flavor: Flavor, source: &str) -> bool {
    match flavor {
        Flavor::Cargo => source.starts_with("registry+") || source.starts_with("sparse+"),
        Flavor::Uv => source.starts_with("{ registry = \"") && source.ends_with("\" }"),
        Flavor::Poetry => source.is_empty(),
    }
}

/// A block's own `resolution-markers` array (uv), if any.
fn markers(block: &str) -> Option<&str> {
    const HEAD: &str = "\nresolution-markers = [\n";
    let i = block.find(HEAD)?;
    let rest = &block[i..];
    let end = rest[1..].find("\n]\n").map_or(rest.len(), |e| e + 1 + 3);
    Some(&rest[..end])
}

/// A side's bumped block is internally consistent: Cargo's checksum changed
/// from base; every uv sdist/wheel URL and poetry file name is for the new
/// version (and there is at least one).
fn consistent(flavor: Flavor, base: &str, side: &str, base_version: &str, version: &str) -> bool {
    match flavor {
        Flavor::Cargo => {
            fn sum(t: &str) -> Option<&str> {
                t.lines().find(|l| l.starts_with("checksum = \""))
            }
            sum(side).is_some_and(|s| Some(s) != sum(base))
        }
        Flavor::Uv | Flavor::Poetry => {
            let prefix = if flavor == Flavor::Uv {
                "url = \""
            } else {
                "file = \""
            };
            let mut n = 0usize;
            for l in side.lines() {
                let Some(i) = l.find(prefix) else {
                    continue;
                };
                let Some(file) = l[i + prefix.len()..].split('"').next() else {
                    return false;
                };
                let file = file.rsplit('/').next().unwrap_or(file);
                if !names_version(file, version) || names_version(file, base_version) {
                    return false;
                }
                n += 1;
            }
            n > 0
        }
    }
}

/// A distribution file name for `version`: `-<version>` then `.tar`,
/// `.zip` or `-`.
fn names_version(file: &str, version: &str) -> bool {
    file.match_indices(version).any(|(i, _)| {
        let after = &file[i + version.len()..];
        file[..i].ends_with('-')
            && (after.starts_with(".tar") || after.starts_with(".zip") || after.starts_with('-'))
    })
}

/// The losing side added or rewrote a reference to package `name` in a
/// block other than the bumped one: that dependent was resolved against
/// the losing version, so taking the other side's block is uncertain.
fn new_reference(
    flavor: Flavor,
    base: &HashMap<Key<'_>, &str>,
    d: &Doc<'_, Key<'_>>,
    skip: usize,
    name: &str,
) -> bool {
    let uv_pat = format!("name = \"{name}\"");
    let poetry_name = blocks::pep503(name);
    let mentions = |l: &str, in_sub: bool| match flavor {
        Flavor::Cargo => l.starts_with([' ', '\t']) && cargo_ref(l).is_some_and(|r| r.name == name),
        Flavor::Uv => !l.starts_with("name = ") && l.contains(&uv_pat),
        Flavor::Poetry => in_sub && blocks::pep503(l).contains(&*poetry_name),
    };
    d.blocks.iter().enumerate().any(|(i, blk)| {
        if i == skip {
            return false;
        }
        let old = base.get(&blk.key).copied();
        if old == Some(blk.text) {
            return false;
        }
        let mut in_sub = false;
        // The head of the poetry array we are in, if it names the package:
        // its items (`    {version = "<3", markers = "..."},`) do not.
        let mut head: Option<&str> = None;
        blk.text.lines().skip(1).any(|l| {
            in_sub |= l.starts_with('[');
            if let Some(head) = head.filter(|_| l.starts_with([' ', '\t', ']'])) {
                return !old.is_some_and(|o| in_array(o, head, l));
            }
            let mentioned = mentions(l, in_sub);
            head = (flavor == Flavor::Poetry && mentioned && l.ends_with(" = [")).then_some(l);
            mentioned && !old.is_some_and(|o| o.lines().any(|x| x == l))
        })
    })
}

/// `line` is in the multi-line array of `block` that starts with the line
/// `head` (its closing `]` included).
fn in_array(block: &str, head: &str, line: &str) -> bool {
    block
        .lines()
        .skip_while(|&l| l != head)
        .skip(1)
        .take_while(|l| l.starts_with([' ', '\t', ']']))
        .any(|l| l == line)
}

/// The first top-level table header in `text` (`[metadata]` -> `metadata`).
fn table_name(text: &str) -> Option<&str> {
    text.lines()
        .map(str::trim)
        .find(|l| l.starts_with('[') && l.ends_with(']'))
        .map(|l| l.trim_matches(['[', ']']).trim())
}

/// Lines of `text`, each without its `'\n'`, with its start offset.
fn lines(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::with_capacity(text.len() / 40 + 1);
    let mut start = 0;
    for l in text.split_inclusive('\n') {
        out.push((start, l.strip_suffix('\n').unwrap_or(l)));
        start += l.len();
    }
    out
}

fn is_block_start(line: &str) -> bool {
    line == "[[package]]"
}

/// A top-level table header that ends a block.
fn ends_block(line: &str) -> bool {
    line.starts_with('[') && !line.starts_with("[package.")
}

/// Split a lockfile into blocks; `None` unless it prints back byte for
/// byte and every block has a key.
pub(super) fn parse(text: &str, flavor: Flavor) -> Option<Doc<'_, Key<'_>>> {
    if !text.ends_with('\n')
        || text.contains('\r')
        || text.contains("\"\"\"")
        || text.contains("'''")
    {
        return None;
    }
    let ls = lines(text);
    let at = |i: usize| ls.get(i).map_or(text.len(), |l| l.0);
    let mut i = ls.iter().position(|l| is_block_start(l.1))?;
    let pre = &text[..at(i)];
    let mut doc = Doc {
        pre,
        blocks: Vec::new(),
        post: "",
    };
    loop {
        let next = (i + 1..ls.len())
            .find(|&k| ends_block(ls[k].1))
            .unwrap_or(ls.len());
        let mut end = next;
        while end > i + 1 && ls[end - 1].1.is_empty() {
            end -= 1;
        }
        let block = &text[at(i)..at(end)];
        doc.blocks.push(Block {
            key: key(block, flavor)?,
            text: block,
        });
        if next < ls.len() && is_block_start(ls[next].1) && end + 1 == next {
            i = next;
            continue;
        }
        if ls[next..].iter().any(|l| is_block_start(l.1)) {
            return None;
        }
        doc.post = &text[at(end)..];
        break;
    }
    (doc.render() == text).then_some(doc)
}

/// A quoted TOML basic string with no escapes: `"x"` gives `x`.
fn quoted(v: &str) -> Option<&str> {
    let s = v.strip_prefix('"')?.strip_suffix('"')?;
    (!s.contains(['"', '\\'])).then_some(s)
}

/// The key from a block's text (starting at its `[[package]]` line).
fn key(block: &str, flavor: Flavor) -> Option<Key<'_>> {
    let (mut name, mut version, mut source) = (None, None, None);
    for l in block.lines().skip(1) {
        if l.starts_with('[') {
            break;
        }
        let slot = if let Some(v) = l.strip_prefix("name = ") {
            (&mut name, quoted(v)?)
        } else if let Some(v) = l.strip_prefix("version = ") {
            (&mut version, quoted(v)?)
        } else if let Some(v) = l.strip_prefix("source = ") {
            (&mut source, quoted(v).unwrap_or(v))
        } else {
            continue;
        };
        if slot.0.replace(slot.1).is_some() {
            return None;
        }
    }
    if flavor == Flavor::Poetry {
        const HEAD: &str = "\n[package.source]\n";
        if let Some(i) = block.find(HEAD) {
            let body = &block[i + HEAD.len()..];
            let end = ["\n\n", "\n["]
                .iter()
                .filter_map(|e| body.find(e))
                .min()
                .unwrap_or(body.len());
            if source.replace(body[..end].trim_end_matches('\n')).is_some()
                || body[end..].contains(HEAD)
            {
                return None;
            }
        }
    }
    let name = name?;
    if name.is_empty() {
        return None;
    }
    Some(Key {
        name,
        version: version.unwrap_or(""),
        source: source.unwrap_or(""),
    })
}

/// Block order: name, then version, then source.
fn order(a: &Key<'_>, b: &Key<'_>) -> Ordering {
    a.name
        .cmp(b.name)
        .then_with(|| version_order(a.version, b.version))
        .then_with(|| a.source.cmp(b.source))
}

/// Compare versions piece by piece: runs of digits as numbers, other runs
/// as bytes. When one version is a prefix of the other, a remainder that
/// starts with `-` or a letter (a pre-release: `1.0.0-rc.1`, `1.0rc1`) sorts
/// first; any other remainder (`1.0.1`, `1.0.post1`) sorts last.
pub(super) fn version_order(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a, b);
    loop {
        match (x.is_empty(), y.is_empty()) {
            (true, true) => return Ordering::Equal,
            (true, false) => return remainder(y).reverse(),
            (false, true) => return remainder(x),
            _ => {}
        }
        let (px, rx) = piece(x);
        let (py, ry) = piece(y);
        let dx = px.as_bytes()[0].is_ascii_digit();
        let dy = py.as_bytes()[0].is_ascii_digit();
        let c = if dx && dy {
            let (nx, ny) = (px.trim_start_matches('0'), py.trim_start_matches('0'));
            nx.len().cmp(&ny.len()).then_with(|| nx.cmp(ny))
        } else {
            px.cmp(py)
        };
        if c != Ordering::Equal {
            return c;
        }
        (x, y) = (rx, ry);
    }
}

/// How a longer version compares to its prefix, given what follows.
fn remainder(rest: &str) -> Ordering {
    if rest.starts_with('-') || rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
        Ordering::Less
    } else {
        Ordering::Greater
    }
}

/// Split off the leading run of digits or of non-digits (`s` not empty).
fn piece(s: &str) -> (&str, &str) {
    let digit = s.as_bytes()[0].is_ascii_digit();
    let n = s
        .bytes()
        .position(|c| c.is_ascii_digit() != digit)
        .unwrap_or(s.len());
    s.split_at(n)
}

/// A dependency reference inside a block.
#[derive(Debug, PartialEq, Eq)]
struct Ref<'a> {
    name: &'a str,
    version: Option<&'a str>,
    source: Option<&'a str>,
}

/// The dependency references in a block: Cargo's `dependencies` array;
/// uv's `dependencies` array and its `[package.optional-dependencies]` and
/// `[package.dev-dependencies]` arrays; the keys of poetry's
/// `[package.dependencies]` subtable (name only).
fn refs(flavor: Flavor, block: &str) -> Vec<Ref<'_>> {
    let mut out = Vec::new();
    let mut section_refs = false; // inside a subtable whose arrays are refs
    let mut in_array = false; // inside an array of refs
    let mut poetry_deps = false; // inside poetry's `[package.dependencies]`
    for l in block.lines().skip(1) {
        if l.starts_with('[') {
            section_refs = flavor == Flavor::Uv
                && matches!(
                    l,
                    "[package.optional-dependencies]" | "[package.dev-dependencies]"
                );
            poetry_deps = flavor == Flavor::Poetry && l == "[package.dependencies]";
            in_array = false;
            continue;
        }
        if poetry_deps {
            out.extend(poetry_ref(l));
            continue;
        }
        if !l.starts_with([' ', '\t']) {
            in_array = l.ends_with(" = [") && (section_refs || l == "dependencies = [");
            continue;
        }
        if !in_array {
            continue;
        }
        let r = match flavor {
            Flavor::Cargo => cargo_ref(l),
            Flavor::Uv => uv_ref(l),
            Flavor::Poetry => None,
        };
        out.extend(r);
    }
    out
}

/// ` "name 1.0.0 (registry+...)",`
fn cargo_ref(item: &str) -> Option<Ref<'_>> {
    let s = item.trim().strip_suffix(',')?;
    let s = quoted(s)?;
    let mut parts = s.splitn(3, ' ');
    let name = parts.next()?;
    let version = parts.next();
    let source = parts.next().map(|s| {
        s.strip_prefix('(')
            .and_then(|s| s.strip_suffix(')'))
            .unwrap_or(s)
    });
    Some(Ref {
        name,
        version,
        source,
    })
}

/// `name = ">=1"`, `"zope.interface" = {version = "*", optional = true}`
/// or `name = [` (one entry per marker) in `[package.dependencies]`; not an
/// indented array item.
fn poetry_ref(line: &str) -> Option<Ref<'_>> {
    if line.starts_with([' ', '\t', '#', '}', ']']) {
        return None;
    }
    let (k, _) = line.split_once('=')?;
    let k = k.trim_end();
    let name = quoted(k).unwrap_or(k);
    (!name.is_empty()).then_some(Ref {
        name,
        version: None,
        source: None,
    })
}

/// `    { name = "x", version = "1.0", source = { registry = "..." }, marker = "..." },`
fn uv_ref(item: &str) -> Option<Ref<'_>> {
    let s = item.trim();
    let name = field_str(s, "{ name = \"")?;
    let version = field_str(s, ", version = \"");
    let source = s.find(", source = {").and_then(|i| {
        let from = i + ", source = ".len();
        let end = s[from..].find('}')?;
        Some(&s[from..from + end + 1])
    });
    Some(Ref {
        name,
        version,
        source,
    })
}

/// The string after `prefix` up to the next `"`.
fn field_str<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    let i = s.find(prefix)? + prefix.len();
    s[i..].split('"').next()
}

type Index<'a> = HashMap<Cow<'a, str>, Vec<Key<'a>>>;

/// A package name as the index keys it: as written for Cargo and uv; PEP
/// 503 normalized for poetry, whose dependency keys keep the requirement's
/// spelling (`Jinja2`, `typing_extensions`).
fn index_name(flavor: Flavor, name: &str) -> Cow<'_, str> {
    if flavor == Flavor::Poetry {
        blocks::pep503(name)
    } else {
        Cow::Borrowed(name)
    }
}

fn index<'a>(flavor: Flavor, d: &Doc<'a, Key<'a>>) -> Index<'a> {
    let mut m: Index<'a> = HashMap::with_capacity(d.blocks.len());
    for b in &d.blocks {
        m.entry(index_name(flavor, b.key.name))
            .or_default()
            .push(b.key);
    }
    m
}

/// The reference names exactly one package; for poetry, whose references
/// are a name and a version constraint, at least one.
fn resolves(flavor: Flavor, idx: &Index<'_>, r: &Ref<'_>) -> bool {
    idx.get(&index_name(flavor, r.name)).is_some_and(|keys| {
        let n = keys
            .iter()
            .filter(|k| r.version.map_or(true, |v| v == k.version))
            .filter(|k| r.source.map_or(true, |s| s == k.source))
            .count();
        n == 1 || (flavor == Flavor::Poetry && n > 1)
    })
}

/// A reference in the merged file that resolved on ours or theirs but no
/// longer does: the name of the first merged package with one.
fn breaks_refs<'a>(
    flavor: Flavor,
    m: &Doc<'_, Key<'a>>,
    o: &Doc<'_, Key<'_>>,
    t: &Doc<'_, Key<'_>>,
) -> Option<&'a str> {
    let (mi, oi, ti) = (index(flavor, m), index(flavor, o), index(flavor, t));
    m.blocks
        .iter()
        .find(|b| {
            refs(flavor, b.text).iter().any(|r| {
                !resolves(flavor, &mi, r) && (resolves(flavor, &oi, r) || resolves(flavor, &ti, r))
            })
        })
        .map(|b| b.key.name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pkg(name: &str, version: &str, deps: &[&str]) -> String {
        let mut s = format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\nsource = \"registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"{name}{version}\"\n"
        );
        if !deps.is_empty() {
            s.push_str("dependencies = [\n");
            for d in deps {
                s.push_str(&format!(" \"{d}\",\n"));
            }
            s.push_str("]\n");
        }
        s
    }

    fn cargo(pkgs: &[String]) -> String {
        format!(
            "# This file is automatically @generated by Cargo.\n# It is not intended for manual editing.\nversion = 4\n\n{}",
            pkgs.join("\n")
        )
    }

    #[test]
    fn deletion_vs_version_change_conflicts() {
        let pin = pkg("zz", "1.0.0", &[]);
        let base = cargo(&[pkg("d", "2.0.0", &[]), pin.clone()]);
        let changed = cargo(&[pkg("d", "1.0.0", &[]), pin.clone()]);
        let deleted = cargo(&[pin]);
        for (o, t) in [(&deleted, &changed), (&changed, &deleted)] {
            assert!(matches!(
                merge(Flavor::Cargo, &base, o, t),
                Structured::Conflict(_)
            ));
        }
    }

    #[test]
    fn deletion_vs_multi_version_replacement_conflicts() {
        let pin = pkg("zz", "1.0.0", &[]);
        let d = |vs: &[&str]| {
            let mut v: Vec<String> = vs.iter().map(|x| pkg("d", x, &[])).collect();
            v.push(pin.clone());
            cargo(&v)
        };
        let cases = [
            (d(&["2.0.0"]), d(&[]), d(&["1.0.0", "3.0.0"])),
            (d(&["1.0.0", "2.0.0"]), d(&[]), d(&["3.0.0", "4.0.0"])),
            (d(&["1.0.0", "2.0.0"]), d(&[]), d(&["3.0.0"])),
        ];
        for (b, o, t) in &cases {
            for (x, y) in [(o, t), (t, o)] {
                assert!(
                    matches!(merge(Flavor::Cargo, b, x, y), Structured::Conflict(_)),
                    "{b}\n--\n{x}\n--\n{y}"
                );
            }
        }
    }

    #[test]
    fn cargo_parallel_additions_and_dependency_lists_merge() {
        let base = cargo(&[pkg("app", "0.1.0", &["b"]), pkg("b", "1.0.0", &[])]);
        let ours = cargo(&[
            pkg("a", "1.0.0", &[]),
            pkg("app", "0.1.0", &["a", "b"]),
            pkg("b", "1.0.0", &[]),
        ]);
        let theirs = cargo(&[
            pkg("app", "0.1.0", &["b", "c"]),
            pkg("b", "1.0.0", &[]),
            pkg("c", "2.0.0", &[]),
        ]);
        let want = cargo(&[
            pkg("a", "1.0.0", &[]),
            pkg("app", "0.1.0", &["a", "b", "c"]),
            pkg("b", "1.0.0", &[]),
            pkg("c", "2.0.0", &[]),
        ]);
        assert_eq!(
            merge(Flavor::Cargo, &base, &ours, &theirs),
            Structured::Clean(want.clone())
        );
        assert_eq!(
            merge(Flavor::Cargo, &base, &theirs, &ours),
            Structured::Clean(want)
        );
    }

    #[test]
    fn cargo_conflicts() {
        let base = cargo(&[pkg("app", "0.1.0", &["b"]), pkg("b", "1.0.0", &[])]);
        // Same package added with different content.
        let ours = cargo(&[
            pkg("app", "0.1.0", &["b"]),
            pkg("b", "1.0.0", &[]),
            pkg("c", "1.0.0", &[]),
        ]);
        let theirs = ours.replace("checksum = \"c1.0.0\"", "checksum = \"other\"");
        assert!(merge(Flavor::Cargo, &base, &ours, &theirs).is_conflict());
        // Ours removes `b`; theirs adds `d`, which depends on `b`.
        let ours = cargo(&[pkg("app", "0.1.0", &[])]);
        let theirs = cargo(&[
            pkg("app", "0.1.0", &["b"]),
            pkg("b", "1.0.0", &[]),
            pkg("d", "1.0.0", &["b"]),
        ]);
        assert_eq!(
            merge(Flavor::Cargo, &base, &ours, &theirs).clash_key(),
            Some("package.d")
        );
        // Both sides add a second version of `b`: the bare "b" in each
        // side's new block becomes ambiguous.
        let ours = cargo(&[
            pkg("app", "0.1.0", &["b", "x"]),
            pkg("b", "1.0.0", &[]),
            pkg("x", "1.0.0", &["b"]),
        ]);
        let theirs = cargo(&[
            pkg("app", "0.1.0", &["b 1.0.0", "y"]),
            pkg("b", "1.0.0", &[]),
            pkg("b", "2.0.0", &[]),
            pkg("y", "1.0.0", &["b 2.0.0"]),
        ]);
        assert!(merge(Flavor::Cargo, &base, &ours, &theirs).is_conflict());
    }

    #[test]
    fn version_bump_with_parallel_addition() {
        let base = cargo(&[pkg("app", "0.1.0", &["b"]), pkg("b", "1.0.0", &[])]);
        let ours = cargo(&[pkg("app", "0.1.0", &["b"]), pkg("b", "1.1.0", &[])]);
        let theirs = cargo(&[
            pkg("app", "0.1.0", &["b", "c"]),
            pkg("b", "1.0.0", &[]),
            pkg("c", "1.0.0", &[]),
        ]);
        let want = cargo(&[
            pkg("app", "0.1.0", &["b", "c"]),
            pkg("b", "1.1.0", &[]),
            pkg("c", "1.0.0", &[]),
        ]);
        assert_eq!(
            merge(Flavor::Cargo, &base, &ours, &theirs),
            Structured::Clean(want)
        );
    }

    #[test]
    fn unsupported_inputs() {
        let base = cargo(&[pkg("a", "1.0.0", &[]), pkg("b", "1.0.0", &[])]);
        for bad in [
            cargo(&[pkg("b", "1.0.0", &[]), pkg("a", "1.0.0", &[])]), // unsorted
            cargo(&[pkg("a", "1.0.0", &[]), pkg("a", "1.0.0", &[])]), // duplicate
            base.replace(
                "\n\n[[package]]\nname = \"b\"",
                "\n\n\n[[package]]\nname = \"b\"",
            ), // two blank lines
            base.replace('\n', "\r\n"),
            base.trim_end().to_string(),              // no final newline
            base.replace("name = \"b\"", "name = b"), // not a string
            "version = 4\n".to_string(),              // no packages
        ] {
            assert_eq!(
                merge(Flavor::Cargo, &base, &bad, &base),
                Structured::Unsupported,
                "{bad}"
            );
        }
    }

    #[test]
    fn poetry_blocks_with_subtables_and_metadata() {
        let p = |name: &str, deps: &str| {
            format!(
                "[[package]]\nname = \"{name}\"\nversion = \"1.0\"\noptional = false\nfiles = [\n    {{file = \"{name}.whl\", hash = \"sha256:1\"}},\n]\n{deps}"
            )
        };
        let doc = |pkgs: &[String], hash: &str| {
            format!(
                "# This file is automatically @generated by Poetry 1.8.3 and should not be changed by hand.\n\n{}\n[metadata]\nlock-version = \"2.0\"\npython-versions = \"^3.10\"\ncontent-hash = \"{hash}\"\n",
                pkgs.join("\n")
            )
        };
        let a = p("a", "\n[package.dependencies]\nb = \">=1\"\n");
        let base = doc(&[a.clone(), p("b", "")], "h0");
        let ours = doc(&[a.clone(), p("b", ""), p("c", "")], "h1");
        let theirs = doc(&[a.clone(), p("aa", ""), p("b", "")], "h0");
        let want = doc(&[a.clone(), p("aa", ""), p("b", ""), p("c", "")], "h1");
        assert_eq!(
            merge(Flavor::Poetry, &base, &ours, &theirs),
            Structured::Clean(want)
        );
        // Both sides changed pyproject: the content hash conflicts.
        let theirs = doc(&[a.clone(), p("aa", ""), p("b", "")], "h2");
        assert_eq!(
            merge(Flavor::Poetry, &base, &ours, &theirs).clash_key(),
            Some("metadata")
        );
        // Same name and version from a different source: a different key.
        let src = |url: &str| {
            p(
                "b",
                &format!("\n[package.source]\ntype = \"legacy\"\nurl = \"{url}\"\n"),
            )
        };
        let d = doc(&[src("x")], "h");
        let parsed = parse(&d, Flavor::Poetry).unwrap();
        assert_eq!(
            parsed.blocks[0].key.source,
            "type = \"legacy\"\nurl = \"x\""
        );
    }

    /// A poetry block for `name` 1.0 with `deps` as its
    /// `[package.dependencies]` body (none if empty).
    fn poetry_pkg(name: &str, version: &str, deps: &str) -> String {
        let mut s = format!(
            "[[package]]\nname = \"{name}\"\nversion = \"{version}\"\noptional = false\nfiles = [\n    {{file = \"{name}-{version}.whl\", hash = \"sha256:{name}{version}\"}},\n]\n"
        );
        if !deps.is_empty() {
            s.push_str("\n[package.dependencies]\n");
            s.push_str(deps);
        }
        s
    }

    fn poetry(pkgs: &[String]) -> String {
        format!(
            "# This file is automatically @generated by Poetry 1.8.3 and should not be changed by hand.\n\n{}\n[metadata]\nlock-version = \"2.0\"\npython-versions = \"^3.10\"\ncontent-hash = \"h\"\n",
            pkgs.join("\n")
        )
    }

    #[test]
    fn poetry_refs() {
        let block = "[[package]]\nname = \"x\"\nversion = \"1.0\"\nfiles = [\n    {file = \"x.whl\", hash = \"sha256:1\"},\n]\n\n[package.dependencies]\na = \">=1\"\n\"zope.interface\" = {version = \"*\", optional = true}\nnumpy = [\n    {version = \">=1.26\", markers = \"python_version >= \\\"3.12\\\"\"},\n    {version = \">=1.22\", markers = \"python_version < \\\"3.12\\\"\"},\n]\n\n[package.extras]\nfast = [\"no (>=1)\"]\n";
        let names: Vec<_> = refs(Flavor::Poetry, block).iter().map(|r| r.name).collect();
        assert_eq!(names, ["a", "zope.interface", "numpy"]);
        for (raw, want) in [
            ("requests", "requests"),
            ("Jinja2", "jinja2"),
            ("typing_extensions", "typing-extensions"),
            ("zope.interface", "zope-interface"),
            ("a._-b", "a-b"),
            ("a--b", "a-b"),
        ] {
            assert_eq!(index_name(Flavor::Poetry, raw), want, "{raw}");
        }
        // Cargo and uv names are compared as written.
        assert_eq!(index_name(Flavor::Cargo, "Foo_bar"), "Foo_bar");
    }

    #[test]
    fn poetry_dangling_dependency_cases() {
        let app = |deps: &str| poetry_pkg("app", "1.0", deps);
        let base = poetry(&[
            app("idna = \">=2\"\n"),
            poetry_pkg("certifi", "2025.1", ""),
            poetry_pkg("idna", "3.10", ""),
        ]);
        // (case, ours, theirs, expected: None = conflict on that key)
        let cases: Vec<(&str, String, String, Result<String, &str>)> = vec![
            (
                "ours drops idna, theirs adds a dependent of it",
                poetry(&[app(""), poetry_pkg("certifi", "2025.1", "")]),
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("httpx", "0.28", "idna = \"*\"\n"),
                    poetry_pkg("idna", "3.10", ""),
                ]),
                Err("package.httpx"),
            ),
            (
                "a dependent added under another spelling still dangles",
                poetry(&[app(""), poetry_pkg("certifi", "2025.1", "")]),
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("httpx", "0.28", "IDNA = \"*\"\n"),
                    poetry_pkg("idna", "3.10", ""),
                ]),
                Err("package.httpx"),
            ),
            (
                "a per-marker array dependency dangles too",
                poetry(&[app(""), poetry_pkg("certifi", "2025.1", "")]),
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("httpx", "0.28", "idna = [\n    {version = \">=3\", markers = \"python_version >= \\\"3.12\\\"\"},\n    {version = \">=2\", markers = \"python_version < \\\"3.12\\\"\"},\n]\n"),
                    poetry_pkg("idna", "3.10", ""),
                ]),
                Err("package.httpx"),
            ),
            (
                "ours drops idna and its dependent's reference; theirs adds a package",
                poetry(&[app(""), poetry_pkg("certifi", "2025.1", "")]),
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("six", "1.17", ""),
                ]),
                Ok(poetry(&[
                    app(""),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("six", "1.17", ""),
                ])),
            ),
            (
                "an optional dependency locked on no side is not a break",
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", "PySocks = {version = \"*\", optional = true}\n"),
                    poetry_pkg("idna", "3.10", ""),
                ]),
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("six", "1.17", ""),
                ]),
                Ok(poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", "PySocks = {version = \"*\", optional = true}\n"),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("six", "1.17", ""),
                ])),
            ),
            (
                "a dependency spelled differently from its block resolves",
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("jinja2", "3.1", "MarkupSafe = \">=2\"\n"),
                    poetry_pkg("markupsafe", "3.0", ""),
                ]),
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("six", "1.17", ""),
                ]),
                Ok(poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("jinja2", "3.1", "MarkupSafe = \">=2\"\n"),
                    poetry_pkg("markupsafe", "3.0", ""),
                    poetry_pkg("six", "1.17", ""),
                ])),
            ),
            (
                "two versions of a package (split by markers) still resolve",
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("numpy", "1.26", ""),
                    poetry_pkg("numpy", "2.2", ""),
                    poetry_pkg("pandas", "2.2", "numpy = \">=1.26\"\n"),
                ]),
                poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("six", "1.17", ""),
                ]),
                Ok(poetry(&[
                    app("idna = \">=2\"\n"),
                    poetry_pkg("certifi", "2025.1", ""),
                    poetry_pkg("idna", "3.10", ""),
                    poetry_pkg("numpy", "1.26", ""),
                    poetry_pkg("numpy", "2.2", ""),
                    poetry_pkg("pandas", "2.2", "numpy = \">=1.26\"\n"),
                    poetry_pkg("six", "1.17", ""),
                ])),
            ),
        ];
        for (case, ours, theirs, want) in cases {
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let got = merge(Flavor::Poetry, &base, o, t);
                match &want {
                    Ok(text) => assert_eq!(got, Structured::Clean(text.clone()), "{case}"),
                    Err(key) => assert_eq!(got.clash_key(), Some(*key), "{case}: {got:?}"),
                }
            }
        }
    }

    /// A `Cargo.lock` whose package `p` has `deps`. Every version of `a` and
    /// `c` the cases name has a block, so no reference dangles.
    fn cargo_p(deps: &[&str]) -> String {
        cargo(&[
            pkg("a", "1.0.0", &[]),
            pkg("a", "2.0.0", &[]),
            pkg("a", "3.0.0", &[]),
            pkg("b", "1.0.0", &[]),
            pkg("c", "1.0.0", &[]),
            pkg("p", "1.0.0", deps),
            pkg("z", "1.0.0", &[]),
            pkg("z", "2.0.0", &[]),
        ])
    }

    /// A `uv.lock` whose package `p` has the array `head` with `(name,
    /// marker)` items.
    fn uv_p(head: &str, deps: &[(&str, &str)]) -> String {
        let block = |name: &str| {
            format!("[[package]]\nname = \"{name}\"\nversion = \"1.0\"\nsource = {{ registry = \"https://pypi.org/simple\" }}\n")
        };
        let items: String = deps
            .iter()
            .map(|(n, m)| format!("    {{ name = \"{n}\", marker = \"{m}\" }},\n"))
            .collect();
        let p = format!("{}{head} = [\n{items}]\n", block("p"));
        let blocks = [block("a"), block("b"), block("c"), p, block("z")];
        format!("version = 1\n\n{}", blocks.join("\n"))
    }

    /// A `poetry.lock` whose package `p` has `deps` as its dependencies.
    fn poetry_p(deps: &str) -> String {
        poetry(&[
            poetry_pkg("a", "1.0", ""),
            poetry_pkg("numpy", "1.0", ""),
            poetry_pkg("p", "1.0", deps),
            poetry_pkg("z", "1.0", ""),
        ])
    }

    /// One side removes `p`'s dependency and the other changes it, or both
    /// change it differently.
    #[test]
    fn divergent_dependency_conflicts() {
        const DEPS: &str = "dependencies";
        const EXTRA: &str = "\n[package.optional-dependencies]\nfast";
        let z = ("z", "m1");
        let uv = |head: &str, marker: &str| uv_p(head, &[("a", marker), z]);
        let line = |range: &str| poetry_p(&format!("a = \"{range}\"\nz = \"*\"\n"));
        let array = |items: &[(&str, &str)]| {
            let items: String = items
                .iter()
                .map(|(v, m)| format!("    {{version = \"{v}\", markers = \"{m}\"}},\n"))
                .collect();
            poetry_p(&format!("numpy = [\n{items}]\nz = \"*\"\n"))
        };
        let kept = (">=1.26", "new");
        let deps = |lines: &[&str]| poetry_p(&lines.concat());
        let (a, z_any) = ("a = \"*\"\n", "z = \"*\"\n");
        let cases = [
            (
                "uv, removed and changed",
                Flavor::Uv,
                [uv(DEPS, "m1"), uv_p(DEPS, &[z]), uv(DEPS, "m2")],
            ),
            (
                "uv, changed two ways",
                Flavor::Uv,
                [uv(DEPS, "m1"), uv(DEPS, "m2"), uv(DEPS, "m3")],
            ),
            (
                "uv extra, removed and changed",
                Flavor::Uv,
                [uv(EXTRA, "m1"), uv_p(EXTRA, &[z]), uv(EXTRA, "m2")],
            ),
            (
                "cargo, removed and changed",
                Flavor::Cargo,
                [
                    cargo_p(&["a 1.0.0", "b"]),
                    cargo_p(&["b"]),
                    cargo_p(&["a 2.0.0", "b"]),
                ],
            ),
            (
                "cargo, changed two ways",
                Flavor::Cargo,
                [
                    cargo_p(&["a 1.0.0", "b"]),
                    cargo_p(&["a 2.0.0", "b"]),
                    cargo_p(&["a 3.0.0", "b"]),
                ],
            ),
            (
                "poetry, removed and changed",
                Flavor::Poetry,
                [line(">=1"), poetry_p("z = \"*\"\n"), line(">=2")],
            ),
            (
                "poetry, changed two ways",
                Flavor::Poetry,
                [line(">=1"), line(">=2"), line(">=3")],
            ),
            (
                "poetry marker array, one entry removed and changed",
                Flavor::Poetry,
                [
                    array(&[(">=1.22", "old"), kept]),
                    array(&[kept]),
                    array(&[(">=1.23", "old"), kept]),
                ],
            ),
            (
                "poetry marker array, a different entry changed on each side",
                Flavor::Poetry,
                [
                    array(&[(">=1.22", "old"), kept]),
                    array(&[(">=1.23", "old"), kept]),
                    array(&[(">=1.22", "old"), (">=1.27", "new")]),
                ],
            ),
            (
                "poetry, added with two ranges",
                Flavor::Poetry,
                [deps(&[z_any]), line(">=1"), line(">=2")],
            ),
            (
                "poetry, added with two spellings",
                Flavor::Poetry,
                [
                    deps(&[z_any]),
                    deps(&["\"x.y\" = \"*\"\n", z_any]),
                    deps(&["X_y = \"*\"\n", z_any]),
                ],
            ),
            (
                "poetry, each side removes one of the only two",
                Flavor::Poetry,
                [deps(&[a, z_any]), deps(&[a]), deps(&[z_any])],
            ),
        ];
        for (case, flavor, [base, ours, theirs]) in &cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let got = merge(*flavor, base, o, t);
                assert_eq!(got.clash_key(), Some("package.p"), "{case}: {got:?}");
            }
        }
    }

    /// Changes to different dependencies of `p` merge.
    #[test]
    fn different_dependency_changes_merge() {
        let uv = |deps: &[(&str, &str)]| uv_p("dependencies", deps);
        let (a, z) = (("a", "m1"), ("z", "m1"));
        let deps = |lines: &[&str]| poetry_p(&lines.concat());
        let (a1, a2) = ("a = \">=1\"\n", "a = \">=2\"\n");
        let (z1, z2) = ("z = \">=1\"\n", "z = \">=2\"\n");
        let numpy = |v: &str| {
            format!("numpy = [\n    {{version = \"{v}\", markers = \"m1\"}},\n    {{version = \">=1\", markers = \"m2\"}},\n]\n")
        };
        let (n1, n2) = (numpy(">=1.22"), numpy(">=1.26"));
        let (jinja, typing, zope) = (
            "Jinja2 = \"*\"\n",
            "typing-extensions = \"*\"\n",
            "\"zope.interface\" = {version = \"*\", optional = true}\n",
        );
        let more_files = |lock: String| {
            let file = "    {file = \"p-1.0.whl\", hash = \"sha256:p1.0\"},\n";
            assert_eq!(lock.matches(file).count(), 1);
            lock.replace(
                file,
                &format!("{file}    {{file = \"p-1.1.whl\", hash = \"sha256:x\"}},\n"),
            )
        };
        let cases = [
            (
                "uv, different additions",
                Flavor::Uv,
                [uv(&[z]), uv(&[a, z]), uv(&[("c", "m1"), z])],
                uv(&[a, ("c", "m1"), z]),
            ),
            (
                "uv, one removed, another changed",
                Flavor::Uv,
                [uv(&[a, z]), uv(&[z]), uv(&[a, ("z", "m2")])],
                uv(&[("z", "m2")]),
            ),
            (
                "cargo, different additions",
                Flavor::Cargo,
                [
                    cargo_p(&["b"]),
                    cargo_p(&["a 1.0.0", "b"]),
                    cargo_p(&["b", "c"]),
                ],
                cargo_p(&["a 1.0.0", "b", "c"]),
            ),
            (
                "cargo, one removed, another changed",
                Flavor::Cargo,
                [
                    cargo_p(&["a 1.0.0", "z 1.0.0"]),
                    cargo_p(&["z 1.0.0"]),
                    cargo_p(&["a 1.0.0", "z 2.0.0"]),
                ],
                cargo_p(&["z 2.0.0"]),
            ),
            (
                "poetry, different additions",
                Flavor::Poetry,
                [deps(&[&n1]), deps(&[a1, &n1]), deps(&[&n1, z1])],
                deps(&[a1, &n1, z1]),
            ),
            (
                "poetry, one removed, another changed",
                Flavor::Poetry,
                [deps(&[a1, z1]), deps(&[z1]), deps(&[a1, z2])],
                deps(&[z2]),
            ),
            (
                "poetry, two ranges changed",
                Flavor::Poetry,
                [deps(&[a1, z1]), deps(&[a2, z1]), deps(&[a1, z2])],
                deps(&[a2, z2]),
            ),
            (
                "poetry, a marker array and a line changed",
                Flavor::Poetry,
                [
                    deps(&[a1, &n1, z1]),
                    deps(&[a1, &n2, z1]),
                    deps(&[a2, &n1, z1]),
                ],
                deps(&[a2, &n2, z1]),
            ),
            (
                "poetry, mixed spelling in normalized order",
                Flavor::Poetry,
                [
                    deps(&[a1, typing]),
                    deps(&[a1, jinja, typing]),
                    deps(&[a1, typing, zope]),
                ],
                deps(&[a1, jinja, typing, zope]),
            ),
            (
                "poetry, files on one side, dependencies on the other",
                Flavor::Poetry,
                [deps(&[a1]), more_files(deps(&[a1])), deps(&[a1, z1])],
                more_files(deps(&[a1, z1])),
            ),
        ];
        for (case, flavor, [base, ours, theirs], want) in cases {
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let got = merge(flavor, &base, o, t);
                assert_eq!(got, Structured::Clean(want.clone()), "{case}");
            }
        }
    }

    /// Merging `p`'s dependencies keeps the checks across blocks.
    #[test]
    fn merged_poetry_dependencies_keep_reference_checks() {
        let c = || poetry_pkg("c", "1.0", "");
        let p = |deps: &str| poetry_pkg("p", "1.0", deps);
        let (a, z) = (poetry_pkg("a", "1.0", ""), poetry_pkg("z", "1.0", ""));
        let lock = |c: Option<String>, deps: &str| {
            let blocks = [Some(a.clone()), c, Some(p(deps)), Some(z.clone())];
            poetry(&blocks.into_iter().flatten().collect::<Vec<_>>())
        };
        let base = lock(Some(c()), "a = \"*\"\n");
        let adds = lock(Some(c()), "a = \"*\"\nc = \"*\"\n");
        let drops = lock(None, "a = \"*\"\nz = \"*\"\n");
        for (o, t) in [(&adds, &drops), (&drops, &adds)] {
            let got = merge(Flavor::Poetry, &base, o, t);
            assert_eq!(got.clash_key(), Some("package.p"), "{got:?}");
        }

        // Both sides bump numpy. The lower side also changes what `p` needs
        // of it, only on an array item, which does not name numpy.
        let item = |v: &str| format!("    {{version = \"{v}\", markers = \"m\"}},\n");
        let lock = |v: &str, other: &str, numpy: &str, z: &str| {
            let deps = format!("a = [\n{}]\nnumpy = [\n{numpy}]\n{z}", item(other));
            let numpy = poetry_pkg("numpy", v, "").replace(".whl", "-py3.whl");
            poetry(&[
                poetry_pkg("a", "1.0", ""),
                numpy,
                p(&deps),
                poetry_pkg("z", "1.0", ""),
            ])
        };
        let (old, tight, z) = (item(">=1"), item("<3"), "z = \"*\"\n");
        for (other, case) in [
            (">=1", "tightened"),
            ("<3", "tightened to a line `a` already has"),
        ] {
            let base = lock("1.0", other, &old, "");
            let low = lock("2.0", other, &tight, "");
            let high = lock("3.0", other, &old, z);
            for (o, t) in [(&low, &high), (&high, &low)] {
                let got = merge(Flavor::Poetry, &base, o, t);
                assert_eq!(got.clash_key(), Some("package.numpy"), "{case}: {got:?}");
            }
            // The higher side may change it: its numpy is the one kept.
            let low = lock("2.0", other, &old, z);
            let high = lock("3.0", other, &tight, "");
            let want = lock("3.0", other, &tight, z);
            for (o, t) in [(&low, &high), (&high, &low)] {
                let got = merge(Flavor::Poetry, &base, o, t);
                assert_eq!(got, Structured::Clean(want.clone()), "{case}");
            }
        }
    }

    /// `p`'s `wheels` (uv) or `files` (poetry), as `(file, hash)`, and in uv
    /// its dependencies. The uv lines are not in byte order.
    fn files_p(flavor: Flavor, files: &[(&str, u8)], deps: &[&str]) -> String {
        if flavor == Flavor::Poetry {
            let items: String = files
                .iter()
                .map(|(n, h)| format!("    {{file = \"p-{n}.whl\", hash = \"sha256:{h}\"}},\n"))
                .collect();
            let p = poetry_pkg("p", "1.0", "");
            let (head, _) = p.split_once("files = [").unwrap();
            let p = format!("{head}files = [\n{items}]\n");
            return poetry(&[poetry_pkg("a", "1.0", ""), p, poetry_pkg("z", "1.0", "")]);
        }
        let items: String = files
            .iter()
            .map(|(n, h)| {
                let dir = b'z' - n.as_bytes()[0] + 10;
                format!("    {{ url = \"https://f/{dir}/p-{n}.whl\", hash = \"sha256:{h}\" }},\n")
            })
            .collect();
        let deps: Vec<_> = deps.iter().map(|n| (*n, "m1")).collect();
        uv_p("dependencies", &deps).replace(
            "]\n\n[[package]]\nname = \"z\"",
            &format!("]\nwheels = [\n{items}]\n\n[[package]]\nname = \"z\""),
        )
    }

    #[test]
    fn file_arrays_merge_by_name() {
        let (v, w, x, y, z) = (("v", 1), ("w", 1), ("x", 1), ("y", 1), ("z", 1));
        // The uv lines really are out of byte order.
        let lock = files_p(Flavor::Uv, &[v, w], &[]);
        let urls: Vec<_> = lock.lines().filter(|l| l.contains("url")).collect();
        assert!(urls.len() == 2 && urls[0] > urls[1], "{urls:?}");

        for flavor in [Flavor::Uv, Flavor::Poetry] {
            let p = |files: &[(&str, u8)]| files_p(flavor, files, &["b"]);
            let mut cases = vec![
                (
                    "overlapping additions",
                    [p(&[w]), p(&[w, x, y]), p(&[w, y, z])],
                    p(&[w, x, y, z]),
                ),
                (
                    "disjoint additions",
                    [p(&[w]), p(&[v, w]), p(&[w, x])],
                    p(&[v, w, x]),
                ),
                (
                    "one removed, one added",
                    [p(&[v, w]), p(&[w]), p(&[v, w, x])],
                    p(&[w, x]),
                ),
                (
                    "one rehashed, one added",
                    [p(&[v, w]), p(&[("v", 2), w]), p(&[v, w, x])],
                    p(&[("v", 2), w, x]),
                ),
            ];
            if flavor == Flavor::Uv {
                let d = |files: &[(&str, u8)], deps: &[&str]| files_p(flavor, files, deps);
                cases.push((
                    "wheels unchanged, dependencies on each side",
                    [
                        d(&[v, w], &["b"]),
                        d(&[v, w], &["a", "b"]),
                        d(&[v, w], &["b", "c"]),
                    ],
                    d(&[v, w], &["a", "b", "c"]),
                ));
                cases.push((
                    "wheels changed on one side, dependencies on each side",
                    [
                        d(&[v, w], &["b"]),
                        d(&[v, w, x], &["a", "b"]),
                        d(&[v, w], &["b", "c"]),
                    ],
                    d(&[v, w, x], &["a", "b", "c"]),
                ));
                cases.push((
                    "unsorted wheels, changed on one side only",
                    [
                        d(&[w, v], &["b"]),
                        d(&[w, v, x], &["a", "b"]),
                        d(&[w, v], &["b", "c"]),
                    ],
                    d(&[w, v, x], &["a", "b", "c"]),
                ));
            }
            for (case, [base, ours, theirs], want) in cases {
                for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                    let got = merge(flavor, &base, o, t);
                    assert_eq!(got, Structured::Clean(want.clone()), "{flavor:?}, {case}");
                }
            }
        }
    }

    #[test]
    fn file_arrays_conflict() {
        let (v, w, x, y) = (("v", 1), ("w", 1), ("x", 1), ("y", 1));
        let mut cases = Vec::new();
        for flavor in [Flavor::Uv, Flavor::Poetry] {
            let p = |files: &[(&str, u8)]| files_p(flavor, files, &["b"]);
            cases.extend([
                (
                    "new file, two hashes",
                    flavor,
                    [p(&[v]), p(&[v, ("w", 2)]), p(&[v, ("w", 3)])],
                ),
                (
                    "rehashed two ways",
                    flavor,
                    [p(&[v, w]), p(&[("v", 2), w]), p(&[("v", 3), w])],
                ),
                (
                    "removed and rehashed",
                    flavor,
                    [p(&[v, w]), p(&[w]), p(&[("v", 2), w])],
                ),
                (
                    "out of name order, changed on both sides",
                    flavor,
                    [p(&[w, v]), p(&[w, v, x]), p(&[w, v, y])],
                ),
                (
                    "duplicate file, changed on both sides",
                    flavor,
                    [p(&[v, v]), p(&[v, v, x]), p(&[v, v, y])],
                ),
                (
                    "each side removes one of the only two",
                    flavor,
                    [p(&[v, w]), p(&[v]), p(&[w])],
                ),
            ]);
        }
        // An extra, not the package's files.
        let extra = |marker: &str| {
            let head = "\n[package.optional-dependencies]\nwheels";
            uv_p(head, &[("a", marker), ("z", "m1")])
        };
        cases.push((
            "extra named wheels",
            Flavor::Uv,
            [extra("m1"), extra("m2"), extra("m3")],
        ));
        // A poetry dependency named `files`: only the package's own array
        // may merge by name.
        let dep = |files: &[&str]| {
            let items: String = files
                .iter()
                .map(|f| format!("    {{file = \"{f}\"}},\n"))
                .collect();
            poetry_p(&format!("files = [\n{items}]\n"))
        };
        cases.push((
            "dependency named files",
            Flavor::Poetry,
            [dep(&["v"]), dep(&["v", "w"]), dep(&["v", "w", "x"])],
        ));
        for (case, flavor, [base, ours, theirs]) in &cases {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let got = merge(*flavor, base, o, t);
                let key = Some("package.p");
                assert_eq!(got.clash_key(), key, "{flavor:?}, {case}: {got:?}");
            }
        }
    }

    #[test]
    fn uv_refs() {
        let block = "[[package]]\nname = \"x\"\ndependencies = [\n    { name = \"a\" },\n    { name = \"b\", version = \"1.0\", source = { registry = \"r\" }, marker = \"m\" },\n]\nwheels = [\n    { name = \"no\" },\n]\n\n[package.optional-dependencies]\nfast = [\n    { name = \"c\" },\n]\n\n[package.metadata]\nrequires-dist = [\n    { name = \"no\" },\n]\n";
        let got = refs(Flavor::Uv, block);
        assert_eq!(
            got,
            vec![
                Ref {
                    name: "a",
                    version: None,
                    source: None
                },
                Ref {
                    name: "b",
                    version: Some("1.0"),
                    source: Some("{ registry = \"r\" }")
                },
                Ref {
                    name: "c",
                    version: None,
                    source: None
                },
            ]
        );
    }

    /// `tests/fixtures/bumps/locks/<case>`: base, ours, theirs and
    /// `expected` (absent: must conflict).
    fn lock_case(case: &str) -> [String; 4] {
        let dir = crate::test_support::manifest_dir()
            .join("../../tests/fixtures/bumps/locks")
            .join(case);
        let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
        [read("base"), read("ours"), read("theirs"), read("expected")]
    }

    #[test]
    fn uv_lock_single_block_bump_takes_higher() {
        let [base, ours, theirs, want] = lock_case("uv_lock_single_block_bump_takes_higher");
        assert!(!want.is_empty());
        // Theirs has the higher cachetools (7.0.6 over 7.0.5); ours' lone
        // filelock bump merges as usual.
        assert_eq!(
            merge(Flavor::Uv, &base, &ours, &theirs),
            Structured::Clean(want.clone())
        );
        assert_eq!(
            merge(Flavor::Uv, &base, &theirs, &ours),
            Structured::Clean(want)
        );
        // The same bump with poetry's file lists takes the higher too.
        let p = |v: &str| {
            format!("[[package]]\nname = \"cachetools\"\nversion = \"{v}\"\noptional = false\nfiles = [\n    {{file = \"cachetools-{v}-py3-none-any.whl\", hash = \"sha256:{v}\"}},\n    {{file = \"cachetools-{v}.tar.gz\", hash = \"sha256:{v}x\"}},\n]\n")
        };
        let doc = |v: &str| format!("# poetry\n\n{}\n[metadata]\ncontent-hash = \"h\"\n", p(v));
        assert_eq!(
            merge(Flavor::Poetry, &doc("5.0"), &doc("5.1"), &doc("5.2")),
            Structured::Clean(doc("5.2"))
        );
    }

    #[test]
    fn uv_lock_split_by_markers_conflicts() {
        // flask e4e4bf6543ac: ours dropped Python 3.9 and with it the second
        // cachetools block and the markers; theirs bumped one of two blocks.
        let [base, ours, theirs, _] = lock_case("uv_lock_split_by_markers_conflicts");
        assert!(merge(Flavor::Uv, &base, &ours, &theirs).is_conflict());
        assert!(merge(Flavor::Uv, &base, &theirs, &ours).is_conflict());
        // One block per side, but the in-block resolution-markers changed.
        let [base, ours, theirs, _] = lock_case("uv_lock_single_block_bump_takes_higher");
        let marked = |t: &str, m: &str| {
            t.replacen(
                "source = { registry = \"https://pypi.org/simple\" }\nsdist",
                &format!("source = {{ registry = \"https://pypi.org/simple\" }}\nresolution-markers = [\n    \"{m}\",\n]\nsdist"),
                1,
            )
        };
        let ours = marked(&ours, "python_full_version >= '3.11'");
        assert_ne!(ours, lock_case("uv_lock_single_block_bump_takes_higher")[1]);
        let theirs = marked(&theirs, "python_full_version >= '3.10'");
        let base = marked(&base, "python_full_version >= '3.10'");
        assert!(merge(Flavor::Uv, &base, &ours, &theirs).is_conflict());
    }

    #[test]
    fn cargo_lock_bump_with_pinned_dependent_conflicts() {
        // Ours bumps serde to 1.0.220 and adds serde_json pinning it;
        // theirs bumps serde to 1.0.221.
        let [base, ours, theirs, _] = lock_case("cargo_lock_bump_with_pinned_dependent_conflicts");
        assert!(merge(Flavor::Cargo, &base, &ours, &theirs).is_conflict());
        assert!(merge(Flavor::Cargo, &base, &theirs, &ours).is_conflict());
        // Even past the new-reference guard, the dangling-reference check
        // catches the pin on the dropped version.
        let (b, o, t) = (
            parse(&base, Flavor::Cargo).unwrap(),
            parse(&ours, Flavor::Cargo).unwrap(),
            parse(&theirs, Flavor::Cargo).unwrap(),
        );
        let at =
            |d: &Doc<'_, Key<'_>>| d.blocks.iter().position(|x| x.key.name == "serde").unwrap();
        let bumps = [Bump {
            loser: Side::Ours,
            loser_at: at(&o),
            winner_at: at(&t),
        }];
        let o2 = rewrite(&o, &t, Side::Ours, &bumps);
        let text = blocks::merge(&b, &o2, &t, order, |k: &Key<'_>| Some(k.name), true).unwrap();
        let m = parse(&text, Flavor::Cargo).unwrap();
        assert!(text.contains("version = \"1.0.221\""));
        assert!(breaks_refs(Flavor::Cargo, &m, &o, &t).is_some());
        // Without the pinned dependent (the plain divergent bump), the
        // higher bump merges clean.
        let plain = std::fs::read_to_string(
            crate::test_support::manifest_dir()
                .join("src/structured/fixtures/cargo_lock_divergent_bump/ours"),
        )
        .unwrap();
        assert_eq!(
            merge(Flavor::Cargo, &base, &plain, &theirs),
            Structured::Clean(theirs.clone())
        );
    }

    #[test]
    fn both_sides_bump_stays_conflict_when_uncertain() {
        let base = cargo(&[pkg("app", "0.1.0", &["b"]), pkg("b", "1.0.0", &[])]);
        let side = |v: &str| cargo(&[pkg("app", "0.1.0", &["b"]), pkg("b", v, &[])]);
        // Higher wins, either way round.
        let want = side("1.2.0");
        assert_eq!(
            merge(Flavor::Cargo, &base, &side("1.1.0"), &side("1.2.0")),
            Structured::Clean(want.clone())
        );
        assert_eq!(
            merge(Flavor::Cargo, &base, &side("1.2.0"), &side("1.1.0")),
            Structured::Clean(want)
        );
        for (ours, theirs) in [
            // A downgrade on one side.
            (side("0.9.0"), side("1.2.0")),
            // Not semver.
            (side("1.1"), side("1.2.0")),
            // The checksum did not move with the version.
            (side("1.1.0").replace("b1.1.0", "b1.0.0"), side("1.2.0")),
            // A git source.
            (
                side("1.1.0").replace("registry+https://github.com/rust-lang/crates.io-index\"\nchecksum = \"b1.1.0\"", "git+https://x#1\"\nchecksum = \"b1.1.0\""),
                side("1.2.0"),
            ),
            // The losing side added a dependent of the package.
            (
                cargo(&[pkg("app", "0.1.0", &["b", "c"]), pkg("b", "1.1.0", &[]), pkg("c", "1.0.0", &["b"])]),
                side("1.2.0"),
            ),
        ] {
            assert!(merge(Flavor::Cargo, &base, &ours, &theirs).is_conflict(), "{ours}");
            assert!(merge(Flavor::Cargo, &base, &theirs, &ours).is_conflict(), "{ours}");
        }
        // The winning side's new dependent is fine.
        let theirs = cargo(&[
            pkg("app", "0.1.0", &["b", "c"]),
            pkg("b", "1.2.0", &[]),
            pkg("c", "1.0.0", &["b"]),
        ]);
        assert_eq!(
            merge(Flavor::Cargo, &base, &side("1.1.0"), &theirs),
            Structured::Clean(theirs)
        );
        // uv: a file name still for the base version.
        let [base, ours, theirs, _] = lock_case("uv_lock_single_block_bump_takes_higher");
        let stale = ours.replacen("cachetools-7.0.5.tar.gz", "cachetools-7.0.4.tar.gz", 1);
        assert_ne!(stale, ours);
        assert!(merge(Flavor::Uv, &base, &stale, &theirs).is_conflict());
    }

    #[test]
    fn version_order_cases() {
        let ordered = [
            "0.1.0",
            "0.9.0",
            "0.10.0",
            "1.0.0-alpha",
            "1.0.0-alpha.2",
            "1.0.0-alpha.10",
            "1.0.0",
            "1.0.1",
            "1.0.1.post1",
            "2.0rc1",
            "2.0",
        ];
        for w in ordered.windows(2) {
            assert_eq!(version_order(w[0], w[1]), Ordering::Less, "{w:?}");
            assert_eq!(version_order(w[1], w[0]), Ordering::Greater, "{w:?}");
        }
    }
}
