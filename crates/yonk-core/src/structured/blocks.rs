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
//! that gained a dependency on each side; see [`merge_segments`]). The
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
/// allows [`merge_segments`] on blocks changed on both sides. `group` names the package a key is a version of (`None`: no
/// grouping): per group, the merged keys must be exactly ours or exactly
/// theirs, so two sides that each moved a package to a different version
/// conflict instead of keeping both.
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
    if from_ours.is_empty() && from_theirs.is_empty() {
        return Err(Failure::Unsupported);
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
    let split = gm
        .iter()
        .find(|(name, keys)| go.get(*name) != Some(*keys) && gt.get(*name) != Some(*keys));
    if let Some(k) = split.and_then(|(_, keys)| keys.iter().next()) {
        return Err(Failure::Conflict(Part::Block(*k)));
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
/// per line, `]`).
#[derive(Debug, PartialEq, Eq)]
enum Seg<'a> {
    Line(&'a str),
    Array {
        head: &'a str,
        items: Vec<&'a str>,
        close: &'a str,
    },
}

fn segments(text: &str) -> Vec<Seg<'_>> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut out = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let body = line.trim_end();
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
/// three versions; each array's items must be in byte order (and, in TOML,
/// end with `,`); per array, the items for
/// each dependency name must all come from one side (so `{ name = "x",
/// marker = "a" }` on one side and `{ name = "x", marker = "b" }` on the
/// other is a conflict, not both). `None` when any of this does not hold.
pub(super) fn merge_segments(b: &str, o: &str, t: &str) -> Option<String> {
    let (sb, so, st) = (segments(b), segments(o), segments(t));
    if sb.len() != so.len() || so.len() != st.len() {
        return None;
    }
    let mut out = String::with_capacity(o.len() + t.len() / 4);
    for ((xb, xo), xt) in sb.iter().zip(&so).zip(&st) {
        match (xb, xo, xt) {
            (Seg::Line(lb), Seg::Line(lo), Seg::Line(lt)) if lb == lo && lo == lt => {
                out.push_str(lo)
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
                out.push_str(ho);
                for item in merge_items(ib, io, it, !co.is_empty())? {
                    out.push_str(item);
                }
                out.push_str(co);
            }
            _ => return None,
        }
    }
    Some(out)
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
    let (go, gt, gm) = (groups(o), groups(t), groups(&merged));
    for (name, items) in &gm {
        if go.get(name) != Some(items) && gt.get(name) != Some(items) {
            return None;
        }
    }
    Some(merged)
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
