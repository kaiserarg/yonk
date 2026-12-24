//! The shared engine for lockfiles made of keyed blocks: `Cargo.lock`,
//! `uv.lock`, `poetry.lock` ([`super::toml_lock`]) and `yarn.lock`
//! ([`super::yarn_lock`]).
//!
//! A format parses a file into a [`Doc`]: a preamble, a run of blocks
//! separated by exactly one blank line, each with a key, and a postamble.
//! The parse only counts when printing the `Doc` back gives the input byte
//! for byte, so the output never reformats a file.
//!
//! [`merge`] is a 3-way merge of the keyed blocks: added by either side,
//! kept; removed by either side (and not changed by the other), removed; the
//! same key with different text on the two sides is a
//! [`super::Structured::Conflict`], unless the format allows a sub-merge and the two
//! sides only changed the membership of one-item-per-line arrays (a crate
//! that gained a dependency on each side; see [`merge_segments`]). The files of
//! a package (uv's `wheels`, poetry's `files`) merge by file name, and the
//! entries of poetry's `[package.dependencies]` table by dependency name. The
//! preamble and postamble merge the same way, without the sub-merge. Blocks
//! are written in the format's order; every input must already be in that
//! order, or the merge is [`super::Structured::Unsupported`].

/// Why [`merge`] gave up.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Failure<K> {
    /// Input the engine does not handle: use the line merge.
    Unsupported,
    /// Both sides changed this part differently.
    Conflict(Part<K>),
}

/// Where a [`Failure::Conflict`] is.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Part<K> {
    /// The preamble.
    Pre,
    /// The postamble.
    Post,
    /// A block: changed on both sides, or one of the package versions that
    /// the two sides each picked differently.
    Block(K),
}
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;

/// A lockfile split into keyed blocks.
#[derive(Debug)]
pub(super) struct Doc<'a, K> {
    /// Everything before the first block, blank lines included.
    pub pre: &'a str,
    /// Each block's text ends with `'\n'`; blocks are separated by one blank
    /// line.
    pub blocks: Vec<Block<'a, K>>,
    /// Everything after the last block's text.
    pub post: &'a str,
}

/// One keyed block.
#[derive(Debug)]
pub(super) struct Block<'a, K> {
    pub key: K,
    pub text: &'a str,
}

impl<K> Doc<'_, K> {
    /// The document as text: preamble, blocks joined by a blank line,
    /// postamble.
    pub fn render(&self) -> String {
        render(
            self.pre,
            self.blocks.iter().map(|b| b.text),
            self.post,
            self.pre.len()
                + self.post.len()
                + self.blocks.iter().map(|b| b.text.len() + 1).sum::<usize>(),
        )
    }
}

fn render<'s>(pre: &str, blocks: impl Iterator<Item = &'s str>, post: &str, cap: usize) -> String {
    let mut out = String::with_capacity(cap);
    out.push_str(pre);
    for (i, b) in blocks.enumerate() {
        if i > 0 {
            out.push('\n');
        }
        out.push_str(b);
    }
    out.push_str(post);
    out
}

/// Merge three parsed versions. `cmp` is the format's block order; `sub`
/// allows [`merge_segments`] on blocks changed on both sides. `group` names
/// the package a key is a version of (`None`: no grouping): per group, the
/// merged keys must be exactly ours or exactly theirs, so two sides that each
/// moved a package to a different version conflict instead of keeping both,
/// and two sides that each removed a different version conflict instead of
/// keeping none.
pub(super) fn merge<K: Eq + Hash + Copy, G: Eq + Hash>(
    b: &Doc<'_, K>,
    o: &Doc<'_, K>,
    t: &Doc<'_, K>,
    cmp: impl Fn(&K, &K) -> Ordering,
    group: impl Fn(&K) -> Option<G>,
    sub: bool,
) -> Result<String, Failure<K>> {
    for d in [b, o, t] {
        if d.blocks.is_empty()
            || d.blocks
                .windows(2)
                .any(|w| cmp(&w[0].key, &w[1].key) != Ordering::Less)
        {
            return Err(Failure::Unsupported);
        }
    }
    let (bm, om, tm) = (keyed(b)?, keyed(o)?, keyed(t)?);
    // No sub-merge here: a union of uv's `resolution-markers` is not a
    // resolution either side made.
    let pre = merge_value(Some(b.pre), Some(o.pre), Some(t.pre), false)
        .map_err(|Clash| Failure::Conflict(Part::Pre))?;
    let post = merge_value(Some(b.post), Some(o.post), Some(t.post), false)
        .map_err(|Clash| Failure::Conflict(Part::Post))?;
    let (Some(pre), Some(post)) = (pre, post) else {
        return Err(Failure::Unsupported);
    };

    let mut from_ours = Vec::with_capacity(o.blocks.len());
    for blk in &o.blocks {
        let k = blk.key;
        if let Some(text) = merge_value(
            bm.get(&k).copied(),
            Some(blk.text),
            tm.get(&k).copied(),
            sub,
        )
        .map_err(|Clash| Failure::Conflict(Part::Block(k)))?
        {
            from_ours.push((k, text));
        }
    }
    let mut from_theirs = Vec::new();
    for blk in t.blocks.iter().filter(|blk| !om.contains_key(&blk.key)) {
        let k = blk.key;
        if let Some(text) = merge_value(bm.get(&k).copied(), None, Some(blk.text), sub)
            .map_err(|Clash| Failure::Conflict(Part::Block(k)))?
        {
            from_theirs.push((k, text));
        }
    }
    let groups = |keys: &mut dyn Iterator<Item = K>| {
        let mut g: HashMap<G, HashSet<K>> = HashMap::new();
        for k in keys {
            if let Some(name) = group(&k) {
                g.entry(name).or_default().insert(k);
            }
        }
        g
    };
    let go = groups(&mut o.blocks.iter().map(|b| b.key));
    let gt = groups(&mut t.blocks.iter().map(|b| b.key));
    let gm = groups(&mut from_ours.iter().chain(&from_theirs).map(|(k, _)| *k));
    // Look up the names of both sides, not of the result: a name that is gone
    // from the result has to be gone from one side too.
    let split = o.blocks.iter().chain(&t.blocks).map(|b| b.key).find(|k| {
        group(k).is_some_and(|name| {
            let keys = gm.get(&name);
            keys != go.get(&name) && keys != gt.get(&name)
        })
    });
    if let Some(k) = split {
        return Err(Failure::Conflict(Part::Block(k)));
    }
    if from_ours.is_empty() && from_theirs.is_empty() {
        return Err(Failure::Unsupported);
    }

    // Both lists are in `cmp` order: merge them without sorting.
    let mut merged: Vec<Cow<'_, str>> = Vec::with_capacity(from_ours.len() + from_theirs.len());
    let mut ti = from_theirs.into_iter().peekable();
    for (k, text) in from_ours {
        while let Some((tk, _)) = ti.peek() {
            if cmp(tk, &k) == Ordering::Less {
                merged.extend(ti.next().map(|(_, t)| t));
            } else {
                break;
            }
        }
        merged.push(text);
    }
    merged.extend(ti.map(|(_, t)| t));
    let cap = pre.len() + post.len() + merged.iter().map(|s| s.len() + 1).sum::<usize>();
    Ok(render(&pre, merged.iter().map(|s| s.as_ref()), &post, cap))
}

fn keyed<'a, K: Eq + Hash + Copy>(d: &Doc<'a, K>) -> Result<HashMap<K, &'a str>, Failure<K>> {
    let map: HashMap<K, &'a str> = d.blocks.iter().map(|b| (b.key, b.text)).collect();
    if map.len() == d.blocks.len() {
        Ok(map)
    } else {
        Err(Failure::Unsupported)
    }
}

/// Both sides changed one block differently.
#[derive(Debug)]
struct Clash;

/// 3-way merge of one block (`None`: absent). `Ok(None)`: removed.
fn merge_value<'a>(
    b: Option<&'a str>,
    o: Option<&'a str>,
    t: Option<&'a str>,
    sub: bool,
) -> Result<Option<Cow<'a, str>>, Clash> {
    if o == t || t == b {
        Ok(o.map(Cow::Borrowed))
    } else if o == b {
        Ok(t.map(Cow::Borrowed))
    } else if let (true, Some(b), Some(o), Some(t)) = (sub, b, o, t) {
        merge_segments(b, o, t)
            .map(|s| Some(Cow::Owned(s)))
            .ok_or(Clash)
    } else {
        Err(Clash)
    }
}

/// A piece of a block: one line, or a multi-line array (`key = [`, one item
/// per line, `]`), or poetry's `[package.dependencies]` table.
#[derive(Debug, PartialEq, Eq)]
enum Seg<'a> {
    Line(&'a str),
    Table {
        head: &'a str,
        entries: Vec<Entry<'a>>,
    },
    Array {
        head: &'a str,
        items: Vec<&'a str>,
        close: &'a str,
    },
}

/// A dependency in a [`Seg::Table`]: its [`pep503`] name and its whole text.
type Entry<'a> = (Cow<'a, str>, &'a str);

/// A Python package name as PEP 503 normalizes it: lower case, with each run
/// of `-`, `_` and `.` as one `-`.
pub(super) fn pep503(name: &str) -> Cow<'_, str> {
    if !name
        .bytes()
        .any(|b| matches!(b, b'_' | b'.') || b.is_ascii_uppercase())
        && !name.contains("--")
    {
        return Cow::Borrowed(name);
    }
    let mut out = String::with_capacity(name.len());
    for c in name.chars() {
        match c {
            '-' | '_' | '.' => {
                if !out.ends_with('-') {
                    out.push('-');
                }
            }
            c => out.push(c.to_ascii_lowercase()),
        }
    }
    Cow::Owned(out)
}

/// The entries of a `[package.dependencies]` table and the number of lines
/// they take, given the text after its header. `None` unless the table looks
/// exactly as Poetry writes it: at least one entry, in strict order of
/// normalized name, up to the end of the block or a blank line before the
/// next table.
fn dependency_table(mut rest: &str) -> Option<(Vec<Entry<'_>>, usize)> {
    let mut entries: Vec<Entry<'_>> = Vec::new();
    let mut count = 0;
    while !rest.is_empty() {
        if let Some(next) = rest.strip_prefix('\n') {
            if !next.starts_with('[') {
                return None;
            }
            break;
        }
        let mut lines = rest.split_inclusive('\n');
        let line = lines.next()?;
        let (name, value) = dependency_line(line)?;
        let mut len = line.len();
        count += 1;
        if value == "[" {
            // An array with one item per marker: indented lines, then `]`.
            let mut items = 0;
            loop {
                let item = lines.next()?;
                len += item.len();
                count += 1;
                if item == "]\n" && items > 0 {
                    break;
                }
                if !item.starts_with([' ', '\t']) || item.contains('\r') {
                    return None;
                }
                items += 1;
            }
        }
        let name = pep503(name);
        if entries.last().is_some_and(|(last, _)| *last >= name) {
            return None;
        }
        entries.push((name, rest.get(..len)?));
        rest = rest.get(len..)?;
    }
    (!entries.is_empty()).then_some((entries, count))
}

/// The name and value of a `name = value` line in `[package.dependencies]`.
/// The value is a string, inline table or array on this line, or the `[` of
/// an array that goes on.
fn dependency_line(line: &str) -> Option<(&str, &str)> {
    let line = line.strip_suffix('\n')?;
    let (name, value, quoted) = match line.strip_prefix('"') {
        Some(rest) => {
            let (name, rest) = rest.split_once('"')?;
            (name, rest.strip_prefix(" = ")?, true)
        }
        None => {
            let (name, value) = line.split_once(" = ")?;
            (name, value, false)
        }
    };
    // A dot in a bare key would be a nested table.
    let named = !name.is_empty()
        && name.bytes().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_') || (quoted && c == b'.')
        });
    let whole = [('"', '"'), ('{', '}'), ('[', ']')]
        .iter()
        .any(|&(open, close)| {
            value.len() >= 2 && value.starts_with(open) && value.ends_with(close)
        });
    (named && !line.contains('\r') && (whole || value == "[")).then_some((name, value))
}

fn segments(text: &str) -> Vec<Seg<'_>> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let body = line.trim_end();
        if line == "[package.dependencies]\n" {
            let start: usize = lines[..=i].iter().map(|l| l.len()).sum();
            if let Some((entries, count)) = dependency_table(&text[start..]) {
                out.push(Seg::Table {
                    head: line,
                    entries,
                });
                i += 1 + count;
                continue;
            }
        }
        // A TOML array: `key = [`, items indented, `]`.
        if !line.starts_with([' ', '\t']) && body.ends_with(" = [") {
            let mut j = i + 1;
            while j < lines.len() && lines[j].starts_with([' ', '\t']) {
                j += 1;
            }
            if j < lines.len() && lines[j].trim_end() == "]" {
                out.push(Seg::Array {
                    head: line,
                    items: lines[i + 1..j].to_vec(),
                    close: lines[j],
                });
                i = j + 1;
                continue;
            }
        }
        // A yarn map of scalars: `  dependencies:`, then `    name: range`
        // lines (no deeper nesting).
        if yaml_key(line, 2) && body.ends_with(':') {
            let mut j = i + 1;
            while j < lines.len() && yaml_key(lines[j], 4) && !lines[j].trim_end().ends_with(':') {
                j += 1;
            }
            let nested = j < lines.len() && lines[j].starts_with("     ");
            if j > i + 1 && !nested {
                out.push(Seg::Array {
                    head: line,
                    items: lines[i + 1..j].to_vec(),
                    close: "",
                });
                i = j;
                continue;
            }
        }
        out.push(Seg::Line(line));
        i += 1;
    }
    out
}

/// `line` is indented by exactly `n` spaces.
fn yaml_key(line: &str, n: usize) -> bool {
    line.len() > n && line.as_bytes()[..n].iter().all(|&c| c == b' ') && line.as_bytes()[n] != b' '
}

/// Merge a block changed on both sides, where the two sides only changed
/// which items are in its one-item-per-line arrays (`dependencies = [`, or
/// yarn's `  dependencies:` map). Every other line must be the same in all
/// three versions; each array's items must be in byte order, end with a
/// newline (and, in TOML, with `,` before it); per array, a dependency name
/// whose items changed on both sides must be changed the same way (so
/// `{ name = "x", marker = "a" }` on one side and `{ name = "x",
/// marker = "b" }` on the other is a conflict, not both, and so is a name
/// that one side removed and the other changed). `None` when any of this
/// does not hold.
///
/// A package's own `wheels = [` or `files = [` array is keyed and ordered by
/// file name instead (see [`merge_files`]), when every item names a file.
/// Under a `[package.*]` subtable those are the names of an extra or a
/// dependency, and the rule above applies.
///
/// Poetry's `[package.dependencies]` table is keyed by dependency name (see
/// [`merge_table`]), when it looks as Poetry writes it; otherwise its lines
/// are plain lines. A block where that table and an array of a later
/// subtable (an extra) both changed is not merged: the extra could name a
/// dependency that the other side removed.
pub(super) fn merge_segments(b: &str, o: &str, t: &str) -> Option<String> {
    let (sb, so, st) = (segments(b), segments(o), segments(t));
    if sb.len() != so.len() || so.len() != st.len() {
        return None;
    }
    let mut out = String::with_capacity(o.len() + t.len() / 4);
    // Before the block's first `[package.*]` subtable.
    let mut top = true;
    let (mut tables, mut table_changed, mut extra_changed) = (0, false, false);
    for ((xb, xo), xt) in sb.iter().zip(&so).zip(&st) {
        match (xb, xo, xt) {
            (Seg::Line(lb), Seg::Line(lo), Seg::Line(lt)) if lb == lo && lo == lt => {
                top &= !lo.starts_with("[package.");
                out.push_str(lo)
            }
            (
                Seg::Table { head, entries: eb },
                Seg::Table { entries: eo, .. },
                Seg::Table { entries: et, .. },
            ) => {
                top = false;
                tables += 1;
                table_changed |= eo != eb || et != eb;
                out.push_str(head);
                for entry in merge_table(eb, eo, et)? {
                    out.push_str(entry);
                }
            }
            (
                Seg::Array {
                    head: hb,
                    items: ib,
                    close: cb,
                },
                Seg::Array {
                    head: ho,
                    items: io,
                    close: co,
                },
                Seg::Array {
                    head: ht,
                    items: it,
                    close: ct,
                },
            ) if hb == ho && ho == ht && cb == co && co == ct => {
                extra_changed |= !top && (io != ib || it != ib);
                out.push_str(ho);
                let files = top
                    && matches!(ho.trim_end(), "wheels = [" | "files = [")
                    && [ib, io, it]
                        .into_iter()
                        .flatten()
                        .all(|i| file_name(ho, i).is_some());
                let items = if files {
                    merge_files(ho, ib, io, it)?
                } else {
                    merge_items(ib, io, it, !co.is_empty())?
                };
                for item in items {
                    out.push_str(item);
                }
                out.push_str(co);
            }
            _ => return None,
        }
    }
    (tables <= 1 && !(table_changed && extra_changed)).then_some(out)
}

/// 3-way merge of the entries of a `[package.dependencies]` table, keyed by
/// normalized name. A dependency that both sides changed (removing it counts)
/// must be changed the same way; an entry is never merged inside.
fn merge_table<'a>(b: &[Entry<'a>], o: &[Entry<'a>], t: &[Entry<'a>]) -> Option<Vec<&'a str>> {
    let texts = |entries: &[Entry<'a>]| entries.iter().map(|e| e.1).collect();
    if o == t || t == b {
        return Some(texts(o));
    }
    if o == b {
        return Some(texts(t));
    }
    let mut by_name: BTreeMap<&str, [Option<&'a str>; 3]> = BTreeMap::new();
    for (side, entries) in [b, o, t].into_iter().enumerate() {
        for (name, text) in entries {
            by_name.entry(name).or_default()[side] = Some(text);
        }
    }
    let merged = merge_named(by_name.into_values())?;
    // An empty table is not written at all.
    (!merged.is_empty()).then_some(merged)
}

/// 3-way merge of values given as `[base, ours, theirs]`. `None` if both
/// sides changed one differently.
fn merge_named<'a>(values: impl Iterator<Item = [Option<&'a str>; 3]>) -> Option<Vec<&'a str>> {
    let mut merged = Vec::with_capacity(values.size_hint().0);
    for [b, o, t] in values {
        merged.extend(if o == t || t == b {
            o
        } else if o == b {
            t
        } else {
            return None;
        });
    }
    Some(merged)
}

/// 3-way set merge of array items. See [`merge_segments`].
fn merge_items<'a>(
    b: &[&'a str],
    o: &[&'a str],
    t: &[&'a str],
    commas: bool,
) -> Option<Vec<&'a str>> {
    for items in [b, o, t] {
        if items.windows(2).any(|w| w[0] >= w[1])
            // Another item could end up on the same line.
            || items.last().is_some_and(|i| !i.ends_with('\n'))
            || (commas && items.iter().any(|i| !i.trim_end().ends_with(',')))
        {
            return None;
        }
    }
    let has = |set: &[&str], x: &str| set.binary_search(&x).is_ok();
    let mut merged: Vec<&'a str> = o
        .iter()
        .chain(t.iter())
        .copied()
        .filter(|&x| {
            let (in_b, in_o, in_t) = (has(b, x), has(o, x), has(t, x));
            if in_o == in_b {
                in_t
            } else {
                in_o
            }
        })
        .collect();
    merged.sort_unstable();
    merged.dedup();
    if merged.is_empty() && !b.is_empty() && !o.is_empty() && !t.is_empty() {
        return None;
    }
    let groups = |items: &[&'a str]| {
        let mut g: BTreeMap<&'a str, Vec<&'a str>> = BTreeMap::new();
        for &i in items {
            g.entry(item_name(i)).or_default().push(i);
        }
        g
    };
    let (gb, go, gt) = (groups(b), groups(o), groups(t));
    // A name that both sides changed must be changed the same way; one that
    // is gone from a side counts as changed. Otherwise the merged items of a
    // name are those of one side, never a mix.
    for name in go.keys().chain(gt.keys()) {
        let (old, left, right) = (gb.get(name), go.get(name), gt.get(name));
        if left != old && right != old && left != right {
            return None;
        }
    }
    Some(merged)
}

/// 3-way merge of a package's files, keyed by [`file_name`]. An array that
/// only one side changed is copied as it is. Otherwise all three must be in
/// strict file name order, and a file that both sides changed (a different
/// hash or URL, or removed on one side) must be changed the same way.
fn merge_files<'a>(
    head: &str,
    b: &[&'a str],
    o: &[&'a str],
    t: &[&'a str],
) -> Option<Vec<&'a str>> {
    if o == t || t == b {
        return Some(o.to_vec());
    }
    if o == b {
        return Some(t.to_vec());
    }
    // Each file's whole line in base, ours and theirs.
    let mut files: BTreeMap<Cow<'a, str>, [Option<&'a str>; 3]> = BTreeMap::new();
    for (side, items) in [b, o, t].into_iter().enumerate() {
        let mut last: Option<Cow<'a, str>> = None;
        for &item in items {
            let name = file_name(head, item)?;
            if !item.ends_with('\n')
                || !item.trim_end().ends_with(',')
                || last.as_ref().is_some_and(|l| *l >= name)
            {
                return None;
            }
            files.entry(name.clone()).or_default()[side] = Some(item);
            last = Some(name);
        }
    }
    let merged = merge_named(files.into_values())?;
    if merged.is_empty() && !b.is_empty() && !o.is_empty() && !t.is_empty() {
        return None;
    }
    Some(merged)
}

/// The file an item of a `wheels = [` (uv) or `files = [` (poetry) array is
/// about. `None` if the item is not one inline table in the form those tools
/// write.
fn file_name<'a>(head: &str, item: &'a str) -> Option<Cow<'a, str>> {
    let item = item.trim();
    // Two tables on one line: the first one's name does not cover the second.
    if item
        .split("},")
        .skip(1)
        .any(|rest| rest.trim_start().starts_with('{'))
    {
        return None;
    }
    let (rest, url) = match head.trim_end() {
        "files = [" => (
            item.strip_prefix("{file = \"")
                .or_else(|| item.strip_prefix("{ file = \""))?,
            false,
        ),
        "wheels = [" => match item.strip_prefix("{ filename = \"") {
            Some(rest) => (rest, false),
            None => (
                item.strip_prefix("{ url = \"")
                    .or_else(|| item.strip_prefix("{ path = \""))?,
                true,
            ),
        },
        _ => return None,
    };
    let (value, _) = rest.split_once('"')?;
    if value.contains('\\') {
        return None;
    }
    let mut name = Cow::Borrowed(value);
    if url {
        let path = value.split(['?', '#']).next()?;
        let last = path.rsplit('/').next()?;
        name = Cow::Borrowed(last);
        // PyTorch's index escapes the `+` of a local version.
        if last.contains('%') {
            let plain = last.replace("%2B", "+").replace("%2b", "+");
            if plain.contains('%') {
                return None;
            }
            name = Cow::Owned(plain);
        }
    }
    (!name.is_empty()).then_some(name)
}

/// The dependency name an array item is about: `name = "x"` in an inline
/// table, else the first word of the item (`"serde 1.0.0",` gives `serde`).
pub(super) fn item_name(item: &str) -> &str {
    if let Some(i) = item.find("name = \"") {
        let rest = &item[i + 8..];
        return rest.split('"').next().unwrap_or(rest);
    }
    item.trim()
        .trim_start_matches(['"', '{'])
        .split([' ', '"', ',', '=', ':'])
        .next()
        .unwrap_or("")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc<'a>(pre: &'a str, blocks: &[(&'a str, &'a str)], post: &'a str) -> Doc<'a, &'a str> {
        Doc {
            pre,
            blocks: blocks
                .iter()
                .map(|&(key, text)| Block { key, text })
                .collect(),
            post,
        }
    }

    fn no_group(_: &&str) -> Option<()> {
        None
    }

    #[test]
    fn version_groups_must_come_from_one_side() {
        let cmp = |a: &&str, b: &&str| a.cmp(b);
        let group = |k: &&str| k.split('@').next().map(str::to_owned);
        let b = doc("", &[("app@1", "app 1\n"), ("x@1", "x 1\n")], "");
        // Each side bumped `app` to a different version.
        let o = doc("", &[("app@2", "app 2\n"), ("x@1", "x 1\n")], "");
        let t = doc("", &[("app@3", "app 3\n"), ("x@1", "x 1\n")], "");
        let got = merge(&b, &o, &t, cmp, group, false);
        assert!(
            matches!(got, Err(Failure::Conflict(Part::Block("app@2" | "app@3")))),
            "{got:?}"
        );
        assert_eq!(
            merge(&b, &o, &t, cmp, no_group, false),
            Ok("app 2\n\napp 3\n\nx 1\n".into())
        );
        // One side bumped `app`, the other bumped `x`.
        let t = doc("", &[("app@1", "app 1\n"), ("x@2", "x 2\n")], "");
        assert_eq!(
            merge(&b, &o, &t, cmp, group, false),
            Ok("app 2\n\nx 2\n".into())
        );
    }

    /// Each side removed a different version and kept the other, so no version
    /// is left: neither side chose that.
    #[test]
    fn vanished_version_group_conflicts() {
        let cmp = |a: &&str, b: &&str| a.cmp(b);
        let group = |k: &&str| k.split('@').next().map(str::to_owned);
        let (a1, a2, z) = (("a@1", "a 1\n"), ("a@2", "a 2\n"), ("z@1", "z 1\n"));
        // With another block in the result, and with nothing left at all.
        for rest in [&[z][..], &[]] {
            let with = |own: &[(&'static str, &'static str)]| doc("", &[own, rest].concat(), "");
            let (b, o, t) = (with(&[a1, a2]), with(&[a1]), with(&[a2]));
            for (o, t, key) in [(&o, &t, "a@1"), (&t, &o, "a@2")] {
                assert_eq!(
                    merge(&b, o, t, cmp, group, true),
                    Err(Failure::Conflict(Part::Block(key)))
                );
            }
        }
        // One side removed the package, the other one version: it is gone.
        let (b, o, t) = (
            doc("", &[a1, a2, z], ""),
            doc("", &[z], ""),
            doc("", &[a1, z], ""),
        );
        for (o, t) in [(&o, &t), (&t, &o)] {
            assert_eq!(merge(&b, o, t, cmp, group, true), Ok("z 1\n".into()));
        }
    }

    #[test]
    fn vanished_dependency_name_conflicts() {
        let toml = |items: &str| format!("dependencies = [\n{items}]\n");
        let yarn = |items: &str| format!("  dependencies:\n{items}");
        let cases = [
            [
                toml(" \"a 1\",\n \"a 2\",\n \"z\",\n"),
                toml(" \"a 1\",\n \"z\",\n"),
                toml(" \"a 2\",\n \"z\",\n"),
            ],
            [
                yarn("    a \"1\"\n    a \"2\"\n    z \"1\"\n"),
                yarn("    a \"1\"\n    z \"1\"\n"),
                yarn("    a \"2\"\n    z \"1\"\n"),
            ],
        ];
        for [b, o, t] in &cases {
            assert_eq!(merge_segments(b, o, t), None);
            assert_eq!(merge_segments(b, t, o), None);
        }
    }

    /// Both sides changed one dependency, each in its own way (removing it
    /// counts). Every case keeps an untouched `z`, so the result is not empty.
    #[test]
    fn divergent_dependency_conflicts() {
        let toml = |items: &str| format!("dependencies = [\n{items}]\n");
        let cargo = |items: &[&str]| {
            let items = items.iter().map(|i| format!(" \"{i}\",\n"));
            toml(&items.chain([" \"z\",\n".into()]).collect::<String>())
        };
        let uv = |a: &str| toml(&format!("{a}    {{ name = \"z\" }},\n"));
        let yarn = |a: &str| format!("  peerDependencies:\n{a}    z \"1\"\n");
        let wheels = |names: &[&str]| {
            let items = names
                .iter()
                .map(|n| format!("    {{ url = \"{n}.whl\" }},\n"));
            format!("wheels = [\n{}]\n", items.collect::<String>())
        };
        let cases = [
            (
                "cargo, removed and changed",
                [cargo(&["a 1"]), cargo(&[]), cargo(&["a 2"])],
            ),
            (
                "uv marker, removed and changed",
                [
                    uv("    { name = \"a\", marker = \"m1\" },\n"),
                    uv(""),
                    uv("    { name = \"a\", marker = \"m2\" },\n"),
                ],
            ),
            (
                "yarn range, removed and changed",
                [yarn("    a \"1\"\n"), yarn(""), yarn("    a \"2\"\n")],
            ),
            (
                "one adds an item, the other replaces with it",
                [cargo(&["a 1"]), cargo(&["a 1", "a 2"]), cargo(&["a 2"])],
            ),
            (
                "one drops both items, the other drops one",
                [cargo(&["a 1", "a 2"]), cargo(&[]), cargo(&["a 1"])],
            ),
        ];
        for (case, [b, o, t]) in &cases {
            assert_eq!(merge_segments(b, o, t), None, "{case}");
            assert_eq!(merge_segments(b, t, o), None, "{case}, swapped");
        }
        for (case, [b, o, t], want) in [
            (
                "different additions",
                [cargo(&[]), cargo(&["a 1"]), cargo(&["c 1"])],
                cargo(&["a 1", "c 1"]),
            ),
            (
                "one removed, another changed",
                [
                    cargo(&["a 1", "c 1"]),
                    cargo(&["c 1"]),
                    cargo(&["a 1", "c 2"]),
                ],
                cargo(&["c 2"]),
            ),
            (
                "the same change, and one more",
                [cargo(&["a 1"]), cargo(&["a 2"]), cargo(&["a 2", "c 1"])],
                cargo(&["a 2", "c 1"]),
            ),
            (
                "wheels, one side adds more than the other",
                [
                    wheels(&["a"]),
                    wheels(&["a", "b"]),
                    wheels(&["a", "b", "c"]),
                ],
                wheels(&["a", "b", "c"]),
            ),
        ] {
            assert_eq!(merge_segments(&b, &o, &t).as_ref(), Some(&want), "{case}");
            assert_eq!(
                merge_segments(&b, &t, &o).as_ref(),
                Some(&want),
                "{case}, swapped"
            );
        }
    }

    /// A poetry block with `deps` as its `[package.dependencies]` entries and
    /// `rest` after them.
    fn poetry(deps: &str, rest: &str) -> String {
        format!("[[package]]\nname = \"p\"\n\n[package.dependencies]\n{deps}{rest}")
    }

    /// Two sides that each add a dependency merge only in a table that looks
    /// as Poetry writes it.
    #[test]
    fn dependency_table_shapes() {
        let extras = "\n[package.extras]\nfast = [\"x\"]\n";
        let extra = |items: &str| format!("\n[package.extras]\nfast = [\n{items}]\n");
        // `b` in base; ours adds `a` before it and theirs `z` after it.
        let sides = |b: &str, rest: &str| {
            [
                poetry(b, rest),
                poetry(&format!("a = \"1\"\n{b}"), rest),
                poetry(&format!("{b}z = \"1\"\n"), rest),
            ]
        };
        for (case, [b, o, t], want) in [
            (
                "last in the block",
                sides("b = \"1\"\n", ""),
                poetry("a = \"1\"\nb = \"1\"\nz = \"1\"\n", ""),
            ),
            (
                "another table follows",
                sides("\"b.c\" = {version = \"*\"}\n", extras),
                poetry(
                    "a = \"1\"\n\"b.c\" = {version = \"*\"}\nz = \"1\"\n",
                    extras,
                ),
            ),
            (
                "extras changed alone",
                [
                    poetry("b = \"1\"\n", &extra("    \"b\",\n")),
                    poetry("b = \"1\"\n", &extra("    \"a\",\n    \"b\",\n")),
                    poetry("b = \"1\"\n", &extra("    \"b\",\n    \"c\",\n")),
                ],
                poetry(
                    "b = \"1\"\n",
                    &extra("    \"a\",\n    \"b\",\n    \"c\",\n"),
                ),
            ),
        ] {
            assert_eq!(merge_segments(&b, &o, &t).as_ref(), Some(&want), "{case}");
            assert_eq!(
                merge_segments(&b, &t, &o).as_ref(),
                Some(&want),
                "{case}, swapped"
            );
        }

        let twice = "\n[package.dependencies]\nq = \"1\"\n";
        let [b, o, t] = sides("b = \"1\"\n", "");
        for (case, [b, o, t]) in [
            ("unsorted", sides("c = \"1\"\nb = \"1\"\n", "")),
            (
                "one name in two spellings",
                sides("b-c = \"1\"\nB_c = \"1\"\n", ""),
            ),
            ("comment", sides("# note\nb = \"1\"\n", "")),
            ("dotted key", sides("b.c = \"1\"\n", "")),
            ("value that goes on", sides("b = {\n", "")),
            ("empty array", sides("b = [\n]\n", "")),
            ("open array", sides("b = [\n    \"1\",\n", "")),
            ("carriage return", sides("b = \"1\"\r\n", "")),
            (
                "entries after a blank line",
                sides("b = \"1\"\n", "\ny = \"1\"\n"),
            ),
            (
                "next table without a blank line",
                sides("b = \"1\"\n", &extras[1..]),
            ),
            ("two tables", sides("b = \"1\"\n", twice)),
            (
                "unterminated last line",
                [
                    b.clone(),
                    o.clone(),
                    t.strip_suffix('\n').unwrap().to_owned(),
                ],
            ),
            (
                "no table on one side",
                [b, o, "[[package]]\nname = \"p\"\n".into()],
            ),
            (
                "dependency removed, extra added",
                [
                    poetry("a = \"1\"\nb = \"1\"\n", &extra("    \"b\",\n")),
                    poetry("b = \"1\"\n", &extra("    \"b\",\n")),
                    poetry("a = \"1\"\nb = \"1\"\n", &extra("    \"a\",\n    \"b\",\n")),
                ],
            ),
        ] {
            assert_eq!(merge_segments(&b, &o, &t), None, "{case}");
            assert_eq!(merge_segments(&b, &t, &o), None, "{case}, swapped");
        }
    }

    /// An item without a newline must not run into the next one.
    #[test]
    fn unterminated_item_is_not_merged() {
        let b = "  dependencies:\n    a \"1\"\n";
        let o = format!("{b}    b \"1\"");
        let t = format!("{b}    c \"1\"\n");
        assert_eq!(merge_segments(b, &o, &t), None);
        assert_eq!(merge_segments(b, &t, &o), None);
    }

    #[test]
    fn keyed_merge_rules() {
        let cmp = |a: &&str, b: &&str| a.cmp(b);
        let b = doc("P\n\n", &[("a", "a1\n"), ("c", "c1\n")], "");
        let o = doc("P\n\n", &[("a", "a1\n"), ("b", "b1\n"), ("c", "c1\n")], "");
        let t = doc("P\n\n", &[("a", "a1\n"), ("d", "d1\n")], "");
        assert_eq!(
            merge(&b, &o, &t, cmp, no_group, false),
            Ok("P\n\na1\n\nb1\n\nd1\n".to_string())
        );
        // Same key, different text.
        let o2 = doc("P\n\n", &[("a", "a2\n"), ("c", "c1\n")], "");
        let t2 = doc("P\n\n", &[("a", "a3\n"), ("c", "c1\n")], "");
        assert_eq!(
            merge(&b, &o2, &t2, cmp, no_group, false),
            Err(Failure::Conflict(Part::Block("a")))
        );
        // Changed on one side, removed on the other.
        let t3 = doc("P\n\n", &[("c", "c1\n")], "");
        assert_eq!(
            merge(&b, &o2, &t3, cmp, no_group, false),
            Err(Failure::Conflict(Part::Block("a")))
        );
        // Out of order input.
        let bad = doc("P\n\n", &[("c", "c1\n"), ("a", "a1\n")], "");
        assert_eq!(
            merge(&b, &bad, &t, cmp, no_group, false),
            Err(Failure::Unsupported)
        );
        // Duplicate keys.
        let dup = doc("P\n\n", &[("a", "a1\n"), ("a", "a1\n")], "");
        assert_eq!(
            merge(
                &b,
                &dup,
                &t,
                |_: &&str, _: &&str| Ordering::Less,
                no_group,
                false
            ),
            Err(Failure::Unsupported)
        );
    }

    #[test]
    fn array_sub_merge() {
        let b = "[[package]]\nname = \"x\"\ndependencies = [\n \"a\",\n \"c\",\n]\n";
        let o = "[[package]]\nname = \"x\"\ndependencies = [\n \"a\",\n \"b\",\n \"c\",\n]\n";
        let t = "[[package]]\nname = \"x\"\ndependencies = [\n \"a\",\n \"d\",\n]\n";
        assert_eq!(
            merge_segments(b, o, t).as_deref(),
            Some("[[package]]\nname = \"x\"\ndependencies = [\n \"a\",\n \"b\",\n \"d\",\n]\n")
        );
        // A non-array line changed on one side: not a sub-merge.
        let t2 = t.replace("name = \"x\"", "name = \"y\"");
        assert_eq!(merge_segments(b, o, &t2), None);
        // Same dependency name, different items on the two sides.
        let o3 = b.replace(" \"c\",", " \"c 1.0.0\",");
        let t3 = b.replace(" \"c\",", " \"c 2.0.0\",");
        assert_eq!(merge_segments(b, &o3, &t3), None);
        // Unsorted items.
        let o4 = b.replace(" \"a\",\n \"c\",", " \"c\",\n \"a\",");
        assert_eq!(merge_segments(b, &o4, t), None);
    }

    #[test]
    fn yarn_map_sub_merge() {
        let head = "\"app@workspace:.\":\n  version: 0.0.0-use.local\n  dependencies:\n";
        let tail = "  dependenciesMeta:\n    fsevents:\n      optional: true\n  linkType: soft\n";
        let blk = |deps: &str| format!("{head}{deps}{tail}");
        let b = blk("    b: \"npm:^1\"\n");
        let o = blk("    a: \"npm:^1\"\n    b: \"npm:^1\"\n");
        let t = blk("    b: \"npm:^1\"\n    c: \"npm:^1\"\n");
        let want = blk("    a: \"npm:^1\"\n    b: \"npm:^1\"\n    c: \"npm:^1\"\n");
        assert_eq!(merge_segments(&b, &o, &t), Some(want));
        // Same dependency, different ranges.
        let o = blk("    b: \"npm:^2\"\n");
        let t = blk("    b: \"npm:^3\"\n");
        assert_eq!(merge_segments(&b, &o, &t), None);
        // A nested map is not merged item by item.
        let nested = |x: &str| format!("{head}{x}");
        let b = nested("  dependenciesMeta:\n    a:\n      optional: true\n");
        let o = nested("  dependenciesMeta:\n    a:\n      optional: false\n");
        let t = nested(
            "  dependenciesMeta:\n    a:\n      optional: true\n    b:\n      optional: true\n",
        );
        assert_eq!(merge_segments(&b, &o, &t), None);
    }

    #[test]
    fn file_names() {
        const W: &str = "wheels = [\n";
        const F: &str = "files = [\n";
        for (head, item, want) in [
            (
                W,
                "    { url = \"https://f/9a/0b/a-1.whl\", hash = \"sha256:0\" },\n",
                Some("a-1.whl"),
            ),
            (
                W,
                "{ url = \"https://f/a.whl\", zstd = { hash = \"h\" }, size = 1 },",
                Some("a.whl"),
            ),
            (
                W,
                "{ url = \"https://f/a.whl#sha256=x/y\" },",
                Some("a.whl"),
            ),
            (W, "{ url = \"https://f/a.whl?x=/y\" },", Some("a.whl")),
            (
                W,
                "{ url = \"https://f/t-2%2Bcpu%2b1.whl\" },",
                Some("t-2+cpu+1.whl"),
            ),
            (W, "{ url = \"https://f/a%20b.whl\" },", None),
            (W, "{ url = \"https://f%20/a.whl\" },", Some("a.whl")),
            (W, "{ path = \"dist/a.whl\" },", Some("a.whl")),
            (W, "{ filename = \"a.whl\" },", Some("a.whl")),
            (W, "{ url = \"https://f/\u{e9}.whl\" },", Some("\u{e9}.whl")),
            (W, "{ url = \"https://f/\" },", None),
            (W, "{ url = \"https://f/a.whl", None),
            (W, "{ url = \"https://f/a\\u0062.whl\" },", None),
            (W, "{ url = \"a.whl\" }, { url = \"b.whl\" },", None),
            (W, "{ name = \"x\" },", None),
            (W, "{file = \"a.whl\"},", None),
            (F, "    {file = \"a.whl\", hash = \"h\"},\n", Some("a.whl")),
            (F, "{ file = \"a.whl\" },", Some("a.whl")),
            (F, "{file = \"\"},", None),
            (F, "{file = \"a.whl},", None),
            (F, "{ url = \"a.whl\" },", None),
            (F, "\u{e9}", None),
            ("dependencies = [\n", "{ url = \"a.whl\" },", None),
        ] {
            assert_eq!(file_name(head, item).as_deref(), want, "{item}");
        }
    }

    #[test]
    fn item_names() {
        for (item, want) in [
            (" \"serde 1.0.0 (registry+x)\",\n", "serde"),
            (" \"serde\",\n", "serde"),
            ("    { name = \"idna\" },\n", "idna"),
            ("    { name = \"a\", marker = \"x\" },\n", "a"),
            (
                "    \"python_full_version >= '3.12'\",\n",
                "python_full_version",
            ),
        ] {
            assert_eq!(item_name(item), want, "{item}");
        }
    }
}

/// Random documents against a small model of the merge rules.
#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::{
        collection::{btree_map, btree_set, vec},
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::{cell::Cell, collections::BTreeSet};

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// The cases are cheap: run more, so the rare shapes come up often enough
    /// to count. (Under a second each in a debug build.)
    fn many() -> Config {
        let config = config();
        Config {
            cases: config.cases.saturating_mul(8),
            ..config
        }
    }

    /// How often a run got to the code under test.
    #[derive(Default)]
    struct Seen(Cell<usize>);

    impl Seen {
        fn add(&self, hit: bool) {
            self.0.set(self.0.get() + usize::from(hit));
        }

        fn at_least(&self, min: usize, what: &str) {
            assert!(self.0.get() >= min, "{what}: {} < {min}", self.0.get());
        }
    }

    // ---- The model. Every number is one digit, so the order of the sets is
    // the byte order of the text.

    /// A package's name and version.
    type Key = (u8, u8);
    /// A dependency's name and version.
    type Deps = BTreeSet<(u8, u8)>;

    #[derive(Clone, PartialEq, Debug)]
    struct Val {
        token: u8,
        deps: Option<Deps>,
    }

    #[derive(Clone, PartialEq, Debug)]
    struct File {
        pre: u8,
        blocks: BTreeMap<Key, Val>,
        post: u8,
    }

    /// How to print and merge a case.
    #[derive(Clone, Copy, Debug)]
    struct Mode {
        /// yarn's syntax, not TOML's.
        yarn: bool,
        grouped: bool,
        sub: bool,
    }

    fn block_text(&(name, version): &Key, val: &Val, yarn: bool) -> String {
        let token = val.token;
        let mut s = if yarn {
            format!("n{name}@{version}:\n  version \"{token}\"\n")
        } else {
            format!("[[package]]\nname = \"n{name}\"\nversion = \"{version}\"\nchecksum = \"{token}\"\n")
        };
        if let Some(deps) = &val.deps {
            s += if yarn {
                "  dependencies:\n"
            } else {
                "dependencies = [\n"
            };
            for (d, v) in deps {
                s += &if yarn {
                    format!("    d{d} \"{v}\"\n")
                } else {
                    format!(" \"d{d} {v}\",\n")
                };
            }
            s += if yarn { "" } else { "]\n" };
        }
        s
    }

    /// The printed parts of a [`File`], for a [`Doc`] to borrow.
    struct Text {
        pre: String,
        blocks: Vec<(Key, String)>,
        post: String,
    }

    impl Text {
        fn doc(&self) -> Doc<'_, Key> {
            Doc {
                pre: &self.pre,
                blocks: self
                    .blocks
                    .iter()
                    .map(|(key, text)| Block { key: *key, text })
                    .collect(),
                post: &self.post,
            }
        }
    }

    impl File {
        /// yarn has no empty map: a block without dependencies has no array.
        fn normal(mut self, yarn: bool) -> Self {
            if yarn {
                for v in self.blocks.values_mut() {
                    v.deps = v.deps.take().filter(|d| !d.is_empty());
                }
            }
            self
        }

        fn text(&self, yarn: bool) -> Text {
            Text {
                pre: format!("# pre {}\n\n", self.pre),
                blocks: self
                    .blocks
                    .iter()
                    .map(|(k, v)| (*k, block_text(k, v, yarn)))
                    .collect(),
                post: format!("\n# post {}\n", self.post),
            }
        }

        /// The whole file, without the engine's `render`.
        fn print(&self, yarn: bool) -> String {
            let t = self.text(yarn);
            let blocks: Vec<String> = t.blocks.into_iter().map(|(_, s)| s).collect();
            format!("{}{}{}", t.pre, blocks.join("\n"), t.post)
        }

        fn versions(&self, name: u8) -> Vec<Key> {
            let keys = self.blocks.keys().copied();
            keys.filter(|k| k.0 == name).collect()
        }
    }

    // ---- What the module docs say the result is.

    #[derive(PartialEq, Debug)]
    enum Want {
        Clean(String),
        Conflict,
        Unsupported,
    }

    /// What the model did on the way, for the reach checks.
    #[derive(Default)]
    struct Trace {
        sub_merged: bool,
        /// Both sides changed one block, and it can't be sub-merged.
        clash: bool,
        /// A package's versions come from neither side.
        split: bool,
        /// As `split`, and no version is left at all.
        vanished: bool,
        dep_vanished: bool,
    }

    /// `None`: both sides changed it differently.
    fn three<T: PartialEq + Clone>(b: &T, o: &T, t: &T) -> Option<T> {
        if o == t || t == b {
            Some(o.clone())
        } else if o == b {
            Some(t.clone())
        } else {
            None
        }
    }

    fn want_deps(b: &Deps, o: &Deps, t: &Deps, trace: &mut Trace) -> Option<Deps> {
        let all: Deps = b.iter().chain(o).chain(t).copied().collect();
        let merged: Deps = all
            .iter()
            .filter(|d| three(&b.contains(d), &o.contains(d), &t.contains(d)).unwrap())
            .copied()
            .collect();
        for (name, _) in &all {
            let of = |s: &Deps| -> Deps { s.iter().filter(|d| d.0 == *name).copied().collect() };
            let m = of(&merged);
            if of(o) != of(b) && of(t) != of(b) && of(o) != of(t) {
                trace.dep_vanished |= m.is_empty();
                return None;
            }
        }
        let emptied = merged.is_empty() && ![b, o, t].iter().any(|s| s.is_empty());
        (!emptied).then_some(merged)
    }

    fn want_sub(b: &Val, o: &Val, t: &Val, trace: &mut Trace) -> Option<Val> {
        let (Some(bd), Some(od), Some(td)) = (&b.deps, &o.deps, &t.deps) else {
            return None;
        };
        if b.token != o.token || o.token != t.token {
            return None;
        }
        let deps = want_deps(bd, od, td, trace)?;
        trace.sub_merged = true;
        Some(Val {
            token: b.token,
            deps: Some(deps),
        })
    }

    fn expected(b: &File, o: &File, t: &File, mode: Mode) -> (Want, Trace) {
        let mut trace = Trace::default();
        if [b, o, t].iter().any(|f| f.blocks.is_empty()) {
            return (Want::Unsupported, trace);
        }
        let pre = three(&b.pre, &o.pre, &t.pre);
        let post = three(&b.post, &o.post, &t.post);
        let mut blocks = BTreeMap::new();
        let keys: BTreeSet<Key> = [b, o, t]
            .iter()
            .flat_map(|f| f.blocks.keys().copied())
            .collect();
        for k in keys {
            let [bv, ov, tv] = [b, o, t].map(|f| f.blocks.get(&k));
            let merged = three(&bv, &ov, &tv).map(|v| v.cloned());
            let merged = merged.or_else(|| match (mode.sub, bv, ov, tv) {
                (true, Some(b), Some(o), Some(t)) => want_sub(b, o, t, &mut trace).map(Some),
                _ => None,
            });
            match merged {
                Some(Some(v)) => {
                    blocks.insert(k, v);
                }
                Some(None) => (),
                None => trace.clash = true,
            }
        }
        let (Some(pre), Some(post), false) = (pre, post, trace.clash) else {
            return (Want::Conflict, trace);
        };
        let merged = File { pre, blocks, post };
        if mode.grouped {
            for name in 0..10 {
                let m = merged.versions(name);
                if m != o.versions(name) && m != t.versions(name) {
                    trace.split = true;
                    trace.vanished |= m.is_empty();
                }
            }
        }
        let want = if trace.split {
            Want::Conflict
        } else if merged.blocks.is_empty() {
            Want::Unsupported
        } else {
            Want::Clean(merged.print(mode.yarn))
        };
        (want, trace)
    }

    fn run(b: &File, o: &File, t: &File, mode: Mode) -> Want {
        let [b, o, t] = [b, o, t].map(|f| f.text(mode.yarn));
        let group = |k: &Key| mode.grouped.then_some(k.0);
        match merge(&b.doc(), &o.doc(), &t.doc(), Ord::cmp, group, mode.sub) {
            Ok(text) => Want::Clean(text),
            Err(Failure::Conflict(_)) => Want::Conflict,
            Err(Failure::Unsupported) => Want::Unsupported,
        }
    }

    // ---- The generator.

    #[derive(Clone, Debug)]
    enum Edit {
        Put(Key, Val),
        Remove(Index),
        Token(Index, u8),
        /// Add the dependency, or remove it if it is there.
        Dep(Index, (u8, u8)),
        /// Remove one of the dependencies.
        DropDep(Index, Index),
        /// Remove the other versions of one block's name.
        Only(Index),
        /// Remove the other versions of one dependency's name.
        OnlyDep(Index, Index),
        Pre(u8),
        Post(u8),
    }

    fn pick<'a>(blocks: &'a mut BTreeMap<Key, Val>, at: &Index) -> Option<&'a mut Val> {
        let n = blocks.len();
        (n > 0).then(|| blocks.values_mut().nth(at.index(n)).unwrap())
    }

    impl File {
        fn edited(&self, edits: &[Edit]) -> File {
            let mut f = self.clone();
            for e in edits {
                match e {
                    Edit::Put(k, v) => {
                        f.blocks.insert(*k, v.clone());
                    }
                    Edit::Remove(at) if !f.blocks.is_empty() => {
                        let k = *f.blocks.keys().nth(at.index(f.blocks.len())).unwrap();
                        f.blocks.remove(&k);
                    }
                    Edit::Remove(_) => (),
                    Edit::Token(at, token) => {
                        if let Some(v) = pick(&mut f.blocks, at) {
                            v.token = *token;
                        }
                    }
                    Edit::Dep(at, dep) => {
                        if let Some(v) = pick(&mut f.blocks, at) {
                            let deps = v.deps.get_or_insert_with(Deps::new);
                            if !deps.remove(dep) {
                                deps.insert(*dep);
                            }
                        }
                    }
                    Edit::DropDep(at, dep) => {
                        let deps = pick(&mut f.blocks, at).and_then(|v| v.deps.as_mut());
                        if let Some(deps) = deps.filter(|d| !d.is_empty()) {
                            let d = *deps.iter().nth(dep.index(deps.len())).unwrap();
                            deps.remove(&d);
                        }
                    }
                    Edit::Only(at) if !f.blocks.is_empty() => {
                        let k = *f.blocks.keys().nth(at.index(f.blocks.len())).unwrap();
                        f.blocks.retain(|x, _| x.0 != k.0 || *x == k);
                    }
                    Edit::Only(_) => (),
                    Edit::OnlyDep(at, dep) => {
                        let deps = pick(&mut f.blocks, at).and_then(|v| v.deps.as_mut());
                        if let Some(deps) = deps.filter(|d| !d.is_empty()) {
                            let d = *deps.iter().nth(dep.index(deps.len())).unwrap();
                            deps.retain(|x| x.0 != d.0 || *x == d);
                        }
                    }
                    Edit::Pre(v) => f.pre = *v,
                    Edit::Post(v) => f.post = *v,
                }
            }
            f
        }
    }

    fn key() -> impl Strategy<Value = Key> {
        (0u8..3, 0u8..3)
    }

    fn dep() -> impl Strategy<Value = (u8, u8)> {
        (0u8..3, 0u8..3)
    }

    fn val() -> impl Strategy<Value = Val> {
        let deps = prop::option::weighted(0.8, btree_set(dep(), 0..5));
        (0u8..3, deps).prop_map(|(token, deps)| Val { token, deps })
    }

    fn file() -> impl Strategy<Value = File> {
        (0u8..3, btree_map(key(), val(), 0..7), 0u8..3).prop_map(|(pre, blocks, post)| File {
            pre,
            blocks,
            post,
        })
    }

    fn edits() -> impl Strategy<Value = Vec<Edit>> {
        let at = any::<Index>;
        vec(
            prop_oneof![
                4 => (key(), val()).prop_map(|(k, v)| Edit::Put(k, v)),
                4 => at().prop_map(Edit::Remove),
                3 => (at(), 0u8..3).prop_map(|(i, t)| Edit::Token(i, t)),
                12 => (at(), dep()).prop_map(|(i, d)| Edit::Dep(i, d)),
                4 => (at(), at()).prop_map(|(i, d)| Edit::DropDep(i, d)),
                1 => (0u8..3).prop_map(Edit::Pre),
                1 => (0u8..3).prop_map(Edit::Post),
            ],
            0..6,
        )
    }

    /// The edits of both sides. Some only remove: that is how each side can
    /// keep a different version of one name.
    fn sides() -> impl Strategy<Value = (Vec<Edit>, Vec<Edit>)> {
        let at = any::<Index>;
        let removals = move || {
            let one = prop_oneof![
                1 => at().prop_map(Edit::Remove),
                1 => (at(), at()).prop_map(|(i, d)| Edit::DropDep(i, d)),
                3 => at().prop_map(Edit::Only),
                4 => (at(), at()).prop_map(|(i, d)| Edit::OnlyDep(i, d)),
            ];
            vec(one, 1..4)
        };
        prop_oneof![2 => (edits(), edits()), 1 => (removals(), removals())]
    }

    fn mode() -> impl Strategy<Value = Mode> {
        // The formats always turn both on.
        (
            any::<bool>(),
            prop::bool::weighted(0.7),
            prop::bool::weighted(0.7),
        )
            .prop_map(|(yarn, grouped, sub)| Mode { yarn, grouped, sub })
    }

    #[test]
    fn merge_matches_model() {
        let seen: [Seen; 8] = Default::default();
        let [clean, conflict, clash, sub, split, vanished, dep_vanished, removed] = &seen;
        TestRunner::new(many())
            .run(&(file(), sides(), mode()), |(b, (oe, te), mode)| {
                let (o, t) = (b.edited(&oe), b.edited(&te));
                let [b, o, t] = [b, o, t].map(|f| f.normal(mode.yarn));
                let (want, trace) = expected(&b, &o, &t, mode);
                prop_assert_eq!(&run(&b, &o, &t, mode), &want);
                prop_assert_eq!(&run(&b, &t, &o, mode), &want, "swapped sides");

                let both = o != b && t != b && o != t;
                let is_clean = matches!(want, Want::Clean(_));
                clean.add(both && is_clean);
                conflict.add(want == Want::Conflict);
                clash.add(trace.clash);
                sub.add(is_clean && trace.sub_merged);
                split.add(trace.split);
                vanished.add(trace.vanished);
                dep_vanished.add(trace.dep_vanished);
                let gone = |k: &Key| o.blocks.contains_key(k) != t.blocks.contains_key(k);
                removed.add(both && is_clean && b.blocks.keys().any(gone));
                Ok(())
            })
            .unwrap();
        clean.at_least(190, "clean, both sides changed");
        conflict.at_least(220, "conflicts");
        clash.at_least(200, "blocks changed differently");
        sub.at_least(30, "clean sub-merges");
        split.at_least(18, "versions from neither side");
        vanished.at_least(10, "names with no version left");
        dep_vanished.at_least(5, "dependency names with no item left");
        removed.at_least(85, "clean, a block removed by one side");
    }

    #[test]
    fn one_side_unchanged() {
        let changed = Seen::default();
        TestRunner::new(config())
            .run(&(file(), edits(), mode()), |(b, e, mode)| {
                let x = b.edited(&e).normal(mode.yarn);
                let b = b.normal(mode.yarn);
                if b.blocks.is_empty() || x.blocks.is_empty() {
                    return Ok(());
                }
                changed.add(x != b);
                let want = Want::Clean(x.print(mode.yarn));
                prop_assert_eq!(&run(&b, &x, &b, mode), &want, "only ours changed");
                prop_assert_eq!(&run(&b, &b, &x, mode), &want, "only theirs changed");
                prop_assert_eq!(&run(&b, &x, &x, mode), &want, "the same change");
                Ok(())
            })
            .unwrap();
        changed.at_least(85, "a side that changed");
    }

    /// Whatever else the sides do, one block that they changed differently is
    /// a conflict.
    #[test]
    fn divergent_block_conflicts() {
        let input = (file(), sides(), key(), val(), dep(), mode());
        TestRunner::new(config())
            .run(&input, |(b, (oe, te), k, v, d, mode)| {
                let (o, t) = (b.edited(&oe), b.edited(&te));
                let token = |token: u8| {
                    let deps = v.deps.clone();
                    Some(Val { token, deps })
                };
                let mut deps = v.deps.clone().unwrap_or_default();
                if !deps.remove(&d) {
                    deps.insert(d);
                }
                let new_deps = Some(Val {
                    token: 3,
                    deps: Some(deps),
                });
                for (what, versions) in [
                    ("two changes", [token(3), token(4), token(5)]),
                    ("change and remove", [token(3), token(4), None]),
                    ("deps and remove", [token(3), new_deps.clone(), None]),
                    ("deps and change", [token(3), new_deps, token(4)]),
                    ("two adds", [None, token(4), token(5)]),
                ] {
                    let mut files = [&b, &o, &t].map(File::clone);
                    for (f, v) in files.iter_mut().zip(versions) {
                        // No side ends up without blocks.
                        f.blocks.insert(
                            (9, 0),
                            Val {
                                token: 0,
                                deps: None,
                            },
                        );
                        match v {
                            Some(v) => f.blocks.insert(k, v),
                            None => f.blocks.remove(&k),
                        };
                    }
                    let [b, o, t] = files.map(|f| f.normal(mode.yarn));
                    for sub in [true, false] {
                        let mode = Mode { sub, ..mode };
                        prop_assert_eq!(run(&b, &o, &t, mode), Want::Conflict, "{}", what);
                        prop_assert_eq!(run(&b, &t, &o, mode), Want::Conflict, "{}", what);
                    }
                }
                Ok(())
            })
            .unwrap();
    }

    // ---- Text the formats' parsers would not all let through.

    /// Lines and small arrays, good and bad.
    const PIECES: &[&str] = &[
        "deps = [\n \"a 1\",\n \"a 2\",\n \"c 1\",\n]\n",
        "deps = [\n { name = \"a\", v = \"1\" },\n { name = \"b\" },\n]\n",
        "deps = [\r\n \"b\",\r\n]\r\n",
        "deps = [\n]\n",
        "  dependencies:\n    a \"1\"\n    c \"1\"\n",
        "  dependencies:\n    a: 1\n    b: 2\n",
        "name = \"x\"\n",
        "deps = [\n",
        "]\n",
        "  dependencies:\n",
        "     nested: 1\n",
        "\n",
        "é = \"é\"\n",
        "tail",
    ];

    /// Lines a side adds, mostly array items.
    const LINES: &[&str] = &[
        " \"a 1\",\n",
        " \"a 3\",\n",
        " \"b\",\n",
        " \"d 1\",\n",
        " \"é\",\n",
        " \"b\",\r\n",
        " \"no comma\"\n",
        " { name = \"a\", v = \"2\" },\n",
        " { name = \"c\" },\n",
        " { name = \"",
        "    a \"2\"\n",
        "    b \"1\"\n",
        "    d: 1\n",
        "    b \"2\"",
        "    map:\n",
        "     five\n",
        "]\n",
        "x = [\n",
        "\n",
    ];

    #[derive(Clone, Debug)]
    enum LineEdit {
        Insert(Index, &'static str),
        Delete(Index),
        /// Insert the line in order into the first run of indented lines that
        /// has a place for it.
        AddItem(&'static str),
        /// Delete an indented line.
        DropItem(Index),
    }

    fn edit_lines(base: &str, edits: &[LineEdit]) -> String {
        let mut lines: Vec<&str> = base.split_inclusive('\n').collect();
        for e in edits {
            match e {
                LineEdit::Insert(at, l) => lines.insert(at.index(lines.len() + 1), l),
                LineEdit::Delete(at) if !lines.is_empty() => {
                    lines.remove(at.index(lines.len()));
                }
                LineEdit::Delete(_) => (),
                LineEdit::AddItem(l) => {
                    let place = (1..=lines.len()).find(|&i| {
                        let prev = lines[i - 1];
                        let after = prev.ends_with("[\n") || prev.ends_with("s:\n");
                        (after || (prev.starts_with(' ') && prev < *l))
                            && lines.get(i).map_or(true, |n| !n.starts_with(' ') || l < n)
                    });
                    if let Some(i) = place {
                        lines.insert(i, l);
                    }
                }
                LineEdit::DropItem(at) => {
                    let items: Vec<usize> = (0..lines.len())
                        .filter(|&i| lines[i].starts_with(' ') && !lines[i].ends_with("s:\n"))
                        .collect();
                    if !items.is_empty() {
                        lines.remove(items[at.index(items.len())]);
                    }
                }
            }
        }
        lines.concat()
    }

    fn texts() -> impl Strategy<Value = [String; 3]> {
        let edits = || {
            let at = any::<Index>;
            let edit = prop_oneof![
                1 => (at(), select(LINES)).prop_map(|(i, l)| LineEdit::Insert(i, l)),
                1 => at().prop_map(LineEdit::Delete),
                6 => select(LINES).prop_map(LineEdit::AddItem),
                4 => at().prop_map(LineEdit::DropItem),
            ];
            vec(edit, 1..3)
        };
        let near = (vec(select(PIECES), 0..4), edits(), edits()).prop_map(|(b, o, t)| {
            let b = b.concat();
            [edit_lines(&b, &o), edit_lines(&b, &t), b]
        });
        let near = near.prop_map(|[o, t, b]| [b, o, t]);
        let line = || prop_oneof![select(PIECES), select(LINES)];
        let mixed = || vec(line(), 0..12).prop_map(|v| v.concat());
        let random = || "(?s).{0,40}";
        prop_oneof![
            16 => near,
            1 => [mixed(), mixed(), mixed()],
            1 => [random(), random(), random()],
        ]
    }

    #[test]
    fn segments_random_text() {
        let (merged, refused) = (Seen::default(), Seen::default());
        TestRunner::new(many())
            .run(&texts(), |[b, o, t]| {
                let got = merge_segments(&b, &o, &t);
                prop_assert_eq!(&got, &merge_segments(&b, &t, &o), "swapped sides");
                for x in [&o, &t] {
                    for s in [merge_segments(&b, x, &b), merge_segments(&b, &b, x)] {
                        prop_assert!(s.is_none() || s.as_ref() == Some(x), "{:?}", s);
                    }
                }
                if let Some(s) = &got {
                    let known: BTreeSet<&str> = [&o, &t]
                        .iter()
                        .flat_map(|s| s.split_inclusive('\n'))
                        .collect();
                    for l in s.split_inclusive('\n') {
                        prop_assert!(known.contains(l), "made-up line {:?}", l);
                    }
                }
                let both = o != b && t != b && o != t;
                merged.add(both && got.is_some());
                refused.add(both && got.is_none());
                Ok(())
            })
            .unwrap();
        merged.at_least(40, "merged, both sides changed");
        refused.at_least(500, "refused, both sides changed");
    }

    /// Lines of a `[package.dependencies]` table, good and bad.
    const ENTRIES: &[&str] = &[
        "a = \"1\"\n",
        "a = \"2\"\n",
        "A = \"1\"\n",
        "b-c = \"1\"\n",
        "\"b.c\" = {version = \"1\"}\n",
        "d = [\n    {version = \"1\"},\n    {version = \"2\"},\n]\n",
        "d = [\n    {version = \"1\"},\n]\n",
        "e = \"1\"\n",
        "e = \"2\"\n",
        "f = \"1\"\n",
    ];
    const ODD: &[&str] = &[
        "\"é\" = \"1\"\n",
        "\" = \"\n",
        "f = \"\n",
        "g = [\n",
        "    \"é\n",
        "]\n",
        "\n",
        "# é\n",
        "[package.dependencies]\n",
        "\n[package.extras]\nx = [\n    \"a\",\n]\n",
        "h = \"1\"",
    ];

    #[test]
    fn dependency_table_random_text() {
        let (merged, refused) = (Seen::default(), Seen::default());
        let text = || {
            // In order (`ENTRIES` is), with now and then an odd line.
            let good = proptest::sample::subsequence(ENTRIES, 1..=5);
            let odd = proptest::option::weighted(0.1, (any::<Index>(), select(ODD)));
            (good, odd).prop_map(|(mut lines, odd)| {
                if let Some((at, l)) = odd {
                    lines.insert(at.index(lines.len() + 1), l);
                }
                format!(
                    "[[package]]\nname = \"p\"\n\n[package.dependencies]\n{}",
                    lines.concat()
                )
            })
        };
        TestRunner::new(many())
            .run(&[text(), text(), text()], |[b, o, t]| {
                let got = merge_segments(&b, &o, &t);
                prop_assert_eq!(&got, &merge_segments(&b, &t, &o), "swapped sides");
                for x in [&o, &t] {
                    for s in [merge_segments(&b, x, &b), merge_segments(&b, &b, x)] {
                        prop_assert!(s.is_none() || s.as_ref() == Some(x), "{:?}", s);
                    }
                }
                let both = o != b && t != b && o != t;
                merged.add(both && got.is_some());
                refused.add(both && got.is_none());
                Ok(())
            })
            .unwrap();
        merged.at_least(20, "merged, both sides changed");
        refused.at_least(500, "refused, both sides changed");
    }

    type RawDoc = (String, Vec<(Key, String)>, String);

    #[test]
    fn garbage_docs_never_panic() {
        let text = || prop_oneof![select(PIECES).prop_map(str::to_owned), "(?s).{0,12}"];
        let raw = move || {
            let blocks = vec((key(), text()), 0..4);
            // Half of them in order, so that some get merged.
            let blocks = (blocks, any::<bool>()).prop_map(|(mut v, sort)| {
                if sort {
                    v.sort_by_key(|b| b.0);
                    v.dedup_by_key(|b| b.0);
                }
                v
            });
            (text(), blocks, text())
        };
        let seen: [Seen; 4] = Default::default();
        let [clean, conflict, unordered, duplicate] = &seen;
        // A third each: all three docs random, or one or two of them the base.
        let input = ([raw(), raw(), raw()], 0u8..3, mode());
        TestRunner::new(config())
            .run(&input, |([b, o, t], same, mode)| {
                let docs: [RawDoc; 3] = match same {
                    0 => [b, o, t],
                    1 => [b.clone(), o, b],
                    _ => [b.clone(), b, t],
                };
                let texts = docs.map(|(pre, blocks, post)| Text { pre, blocks, post });
                let [b, o, t] = texts.each_ref().map(Text::doc);
                let group = |k: &Key| mode.grouped.then_some(k.0);

                let sorted = |d: &Text| d.blocks.windows(2).all(|w| w[0].0 < w[1].0);
                let empty = texts.iter().any(|d| d.blocks.is_empty());
                let bad = !texts.iter().all(sorted);
                let got = merge(&b, &o, &t, Ord::cmp, group, mode.sub);
                let swapped = merge(&b, &t, &o, Ord::cmp, group, mode.sub);
                prop_assert_eq!(got.as_ref().ok(), swapped.as_ref().ok(), "swapped sides");
                if empty || bad {
                    prop_assert_eq!(&got, &Err(Failure::Unsupported));
                }

                // With no real order, only the keys tell a duplicate.
                let unique = |d: &Text| {
                    let keys: BTreeSet<Key> = d.blocks.iter().map(|b| b.0).collect();
                    keys.len() == d.blocks.len()
                };
                let dup = !texts.iter().all(unique);
                let less = |_: &Key, _: &Key| Ordering::Less;
                let any_order = merge(&b, &o, &t, less, group, mode.sub);
                if empty || dup {
                    prop_assert_eq!(&any_order, &Err(Failure::Unsupported));
                }

                clean.add(got.is_ok());
                conflict.add(matches!(got, Err(Failure::Conflict(_))));
                unordered.add(!empty && bad);
                duplicate.add(!empty && dup);
                Ok(())
            })
            .unwrap();
        clean.at_least(28, "clean");
        conflict.at_least(8, "conflicts");
        unordered.at_least(32, "keys out of order");
        duplicate.at_least(10, "duplicate keys");
    }
}
