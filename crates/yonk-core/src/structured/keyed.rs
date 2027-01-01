//! Key-wise 3-way merge shared by the line-based config formats: TOML
//! (`pyproject.toml`, yonk-slg.58) and YAML (GitHub Actions workflows,
//! yonk-slg.59). JSON config files have their own tree in [`super::json`]
//! ([`super::json::merge_config`]), which follows the same rules.
//!
//! A format splits a file into a tree of keyed [`Entry`]s whose texts are
//! slices of the input, so the tree prints back byte for byte. An entry's
//! text holds its leading comments and blank lines, so comments travel with
//! the key they describe and are never dropped.
//!
//! Merge rules, entry by entry: unchanged on one side takes the other side;
//! the same change on both sides is taken once. Changed differently on both
//! sides: two maps (a TOML table, a YAML mapping) merge key by key; anything
//! else (a scalar, an array, a sequence) is merged as lines, on that entry's
//! text alone, and must still be one entry with the same key; otherwise it is
//! a [`Conflict`]. Added on both sides with different values, or changed on
//! one side and removed on the other, is a conflict.
//!
//! Key order follows ours, unless only theirs moved keys around: when ours
//! keeps base's order of the keys all three versions share and theirs does
//! not, the order follows theirs, as git's line merge would (yonk-mgsu).
//! Either way the merged entries are the same; only their order differs. A
//! key only the other side added goes right after the key that precedes it
//! there, past any keys the leading side added at the same place (but before
//! one it added further down: see `places`), so keys
//! both sides appended at the end of a map come out ours first, then theirs
//! (when ours leads).

use crate::line;
use std::borrow::Cow;
use std::collections::HashMap;

/// One keyed entry: a TOML key/value or table, a YAML mapping key.
#[derive(Debug, Clone)]
pub(super) struct Entry<'a> {
    /// The key, normalised (quotes removed), unique among its siblings.
    pub key: String,
    /// The whole entry, leading comments and blank lines included; ends with
    /// `'\n'`.
    pub text: &'a str,
    /// The members, when the entry is a map that merges key by key.
    pub body: Option<Body<'a>>,
}

/// A map: `head`, then each member's text, then `tail`, is the whole text.
#[derive(Debug, Clone, Default)]
pub(super) struct Body<'a> {
    pub head: &'a str,
    pub members: Vec<Entry<'a>>,
    pub tail: &'a str,
}

impl Body<'_> {
    /// The text this body was parsed from.
    pub fn render(&self) -> String {
        let len = self.head.len()
            + self.members.iter().map(|m| m.text.len()).sum::<usize>()
            + self.tail.len();
        let mut out = String::with_capacity(len);
        out.push_str(self.head);
        for m in &self.members {
            out.push_str(m.text);
        }
        out.push_str(self.tail);
        out
    }

    /// Whether two members share a key.
    pub fn has_duplicate_keys(&self) -> bool {
        let mut keys: Vec<&str> = self.members.iter().map(|m| m.key.as_str()).collect();
        keys.sort_unstable();
        keys.windows(2).any(|w| w[0] == w[1])
    }
}

/// The same key changed in different ways on the two sides.
#[derive(Debug)]
pub(super) struct Conflict;

/// Checks that `text`, the line merge of an entry changed on both sides, is
/// still exactly one entry with the key (and nesting) of `ours`.
pub(super) type Check<'c> = &'c dyn Fn(&str, &Entry<'_>) -> bool;

/// A format's own resolution of an entry whose line merge conflicts: given
/// the base, ours and theirs texts of the entry, the merged text, or `None`
/// to keep the conflict. Its result must still pass the [`Check`].
pub(super) type Resolve<'c> = &'c dyn Fn(&str, &str, &str) -> Option<String>;

/// Pick between three versions of an unkeyed piece of text.
fn pick3<'s>(b: Option<&'s str>, o: &'s str, t: &'s str) -> Result<&'s str, Conflict> {
    if o == t || Some(t) == b {
        Ok(o)
    } else if Some(o) == b {
        Ok(t)
    } else {
        Err(Conflict)
    }
}

/// Merge three versions of a map. Returns the merged text and the merged
/// top-level keys, in order.
pub(super) fn merge_body<'e, 'a>(
    b: Option<&'e Body<'a>>,
    o: &'e Body<'a>,
    t: &'e Body<'a>,
    ok: Check<'_>,
) -> Result<(String, Vec<&'e str>), Conflict> {
    merge_body_with(b, o, t, ok, &|_, _, _| None)
}

/// [`merge_body`], with `resolve` tried on every entry whose line merge
/// conflicts before that is reported as a [`Conflict`].
pub(super) fn merge_body_with<'e, 'a>(
    b: Option<&'e Body<'a>>,
    o: &'e Body<'a>,
    t: &'e Body<'a>,
    ok: Check<'_>,
    resolve: Resolve<'_>,
) -> Result<(String, Vec<&'e str>), Conflict> {
    let head = pick3(b.map(|b| b.head), o.head, t.head)?;
    let tail = pick3(b.map(|b| b.tail), o.tail, t.tail)?;
    let members = merge_members(
        b.map_or(&[], |b| &b.members[..]),
        &o.members,
        &t.members,
        ok,
        resolve,
    )?;
    let len = head.len() + members.iter().map(|m| m.1.len()).sum::<usize>() + tail.len();
    let mut out = String::with_capacity(len);
    out.push_str(head);
    let mut keys = Vec::with_capacity(members.len());
    for (k, text) in &members {
        out.push_str(text);
        keys.push(*k);
    }
    out.push_str(tail);
    Ok((out, keys))
}

/// 3-way merge of one entry; `None` is absent. `Ok(None)`: removed.
fn merge_entry<'a>(
    b: Option<&Entry<'a>>,
    o: Option<&Entry<'a>>,
    t: Option<&Entry<'a>>,
    ok: Check<'_>,
    resolve: Resolve<'_>,
) -> Result<Option<Cow<'a, str>>, Conflict> {
    let text = |e: Option<&Entry<'a>>| e.map(|e| e.text);
    let (bt, ot, tt) = (text(b), text(o), text(t));
    if ot == tt || tt == bt {
        return Ok(ot.map(Cow::Borrowed));
    }
    if ot == bt {
        return Ok(tt.map(Cow::Borrowed));
    }
    let (Some(o), Some(t)) = (o, t) else {
        return Err(Conflict); // changed on one side, removed on the other
    };
    if let (Some(ob), Some(tb)) = (&o.body, &t.body) {
        // A map on both sides (or added on both sides) merges key by key.
        match b.map(|b| b.body.as_ref()) {
            None => {
                return merge_body_with(None, ob, tb, ok, resolve).map(|m| Some(Cow::Owned(m.0)))
            }
            Some(Some(bb)) => {
                return merge_body_with(Some(bb), ob, tb, ok, resolve)
                    .map(|m| Some(Cow::Owned(m.0)))
            }
            Some(None) => {}
        }
    }
    let Some(b) = b else {
        return Err(Conflict); // added on both sides, differently
    };
    let lm = line::merge_lines(b.text, o.text, t.text, &line::Labels::default());
    let text = if lm.is_clean() {
        lm.text
    } else {
        resolve(b.text, o.text, t.text).ok_or(Conflict)?
    };
    if text.ends_with('\n') && ok(&text, o) {
        Ok(Some(Cow::Owned(text)))
    } else {
        Err(Conflict)
    }
}

/// 3-way merge of a map's members. See the module docs for the order.
fn merge_members<'e, 'a>(
    b: &'e [Entry<'a>],
    o: &'e [Entry<'a>],
    t: &'e [Entry<'a>],
    ok: Check<'_>,
    resolve: Resolve<'_>,
) -> Result<Vec<(&'e str, Cow<'a, str>)>, Conflict> {
    let index = |m: &'e [Entry<'a>]| -> HashMap<&'e str, &'e Entry<'a>> {
        m.iter().map(|e| (e.key.as_str(), e)).collect()
    };
    let (bi, oi, ti) = (index(b), index(o), index(t));

    // Merge every key first, ours' keys then theirs' own, so which side
    // wins a conflict never depends on the order chosen below.
    let mut merged: HashMap<&'e str, Cow<'a, str>> = HashMap::with_capacity(o.len().max(t.len()));
    for oe in o {
        let k = oe.key.as_str();
        if let Some(v) = merge_entry(
            bi.get(k).copied(),
            Some(oe),
            ti.get(k).copied(),
            ok,
            resolve,
        )? {
            merged.insert(k, v);
        }
    }
    for te in t {
        let k = te.key.as_str();
        if oi.contains_key(k) {
            continue;
        }
        if let Some(v) = merge_entry(bi.get(k).copied(), None, Some(te), ok, resolve)? {
            merged.insert(k, v);
        }
    }

    // The order: ours', unless only theirs moved keys it shares with base
    // and ours; then theirs' (yonk-mgsu). The set of merged entries is the
    // same either way.
    let (lead, lead_i, other, other_i) =
        if reordered(b, &bi, o, &oi, &ti) || !reordered(b, &bi, t, &ti, &oi) {
            (o, &oi, t, &ti)
        } else {
            (t, &ti, o, &oi)
        };
    let mut out: Vec<(&'e str, Cow<'a, str>)> = Vec::with_capacity(merged.len());
    for le in lead {
        let k = le.key.as_str();
        if let Some(v) = merged.remove(k) {
            out.push((k, v));
        }
    }
    // Keys only the other side has: added by it, or removed by the lead.
    // Each goes right after the key that precedes it there, past any keys
    // the lead added at the same place.
    let mut prev: Option<&str> = None;
    // The places of the lead's entries by key, and of the other side's, when
    // first asked for.
    let mut all_places: Option<(HashMap<&str, Place>, Vec<Place>)> = None;
    for (i, e) in other.iter().enumerate() {
        let k = e.key.as_str();
        if lead_i.contains_key(k) {
            prev = Some(k);
            continue;
        }
        let Some(v) = merged.remove(k) else {
            continue;
        };
        let mut at = match prev.and_then(|p| out.iter().position(|(ok, _)| *ok == p)) {
            Some(i) => i + 1,
            None => 0,
        };
        while at < out.len() && !other_i.contains_key(out[at].0) && !bi.contains_key(out[at].0) {
            let (lead_places, other_places) = all_places.get_or_insert_with(|| {
                let keys = |m: &'e [Entry<'a>]| m.iter().map(|e| e.key.as_str());
                let base_at: HashMap<&str, usize> = keys(b).zip(0..).collect();
                let of = |m| places(keys(m).map(|k| base_at.get(k).copied()), b.len());
                (keys(lead).zip(of(lead)).collect(), of(other))
            });
            let lead_place = lead_places.get(out[at].0);
            if lead_place.is_some_and(|&p| other_places[i].before(p)) {
                break;
            }
            at += 1;
        }
        out.insert(at, (k, v));
        prev = Some(k);
    }
    Ok(out)
}

/// The base members a side's member stands in for, `start..end`: those between
/// its nearest neighbours that base has. Empty for a plain addition, the old
/// member for a renamed one.
#[derive(Clone, Copy)]
pub(super) struct Place {
    start: usize,
    end: usize,
}

impl Place {
    /// Whether this place is further up than `other`. False when they start
    /// together (what both sides put at one place comes out ours first), one
    /// is inside the other, or a neighbour was moved.
    pub(super) fn before(self, other: Self) -> bool {
        let in_order = self.start <= self.end && other.start <= other.end;
        in_order && self.start < other.start && self.end <= other.end
    }
}

/// The place of each member of a side, given the index in base of each
/// (`None` for one that base lacks) and the number of base's members.
pub(super) fn places(in_base: impl Iterator<Item = Option<usize>>, base_len: usize) -> Vec<Place> {
    let mut start = 0;
    let mut out: Vec<Place> = Vec::new();
    // The members since the last one that base has: their `end` isn't known.
    let mut open = 0;
    for at in in_base {
        out.push(Place {
            start: at.unwrap_or(start),
            end: at.map_or(base_len, |i| i + 1),
        });
        if let Some(i) = at {
            let last = out.len() - 1;
            out[open..last].iter_mut().for_each(|p| p.end = i);
            open = out.len();
            start = i + 1;
        }
    }
    out
}

/// Whether `side` (indexed `si`) orders the keys it shares with `base`
/// (indexed `bi`) and with the other side (indexed `xi`) differently from
/// `base`.
fn reordered(
    base: &[Entry<'_>],
    bi: &HashMap<&str, &Entry<'_>>,
    side: &[Entry<'_>],
    si: &HashMap<&str, &Entry<'_>>,
    xi: &HashMap<&str, &Entry<'_>>,
) -> bool {
    let s = side
        .iter()
        .map(|e| e.key.as_str())
        .filter(|k| bi.contains_key(k) && xi.contains_key(k));
    let b = base
        .iter()
        .map(|e| e.key.as_str())
        .filter(|k| si.contains_key(k) && xi.contains_key(k));
    !s.eq(b)
}

/// The lines of `text`, each with its start offset and without its line
/// ending (`"\n"` or `"\r\n"`).
pub(super) fn lines(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::with_capacity(text.len() / 32 + 1);
    let mut start = 0;
    for l in text.split_inclusive('\n') {
        let body = l.strip_suffix('\n').unwrap_or(l);
        out.push((start, body.strip_suffix('\r').unwrap_or(body)));
        start += l.len();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{merge_lines, Labels};
    use crate::structured::{jsonc, toml, yaml, Structured};

    /// A file with each of `keys` on top, holding two keys of its own, so that
    /// edits of two neighbours are apart for git too. `deps` holds `own` as
    /// well, where both sides may add a line: a conflict only git has.
    fn blocks(ext: &str, keys: &[String], own: &[&str]) -> String {
        let mut out = String::new();
        for k in keys {
            let old = k.trim_end_matches(['O', 'T']);
            let mut inner = vec![format!("{old}1"), format!("{old}2")];
            if k == "deps" {
                inner.splice(1..1, own.iter().map(|o| o.to_string()));
            }
            let (head, tail) = match ext {
                "jsonc" => (format!("  \"{k}\": {{\n"), "  },\n"),
                "yaml" => (format!("{k}:\n"), ""),
                _ => (format!("[{k}]\n"), "\n"),
            };
            out += &head;
            for i in inner {
                out += &match ext {
                    "jsonc" => format!("    \"{i}\": 1,\n"),
                    "yaml" => format!("  {i}: 1\n"),
                    _ => format!("{i} = 1\n"),
                };
            }
            out += tail;
        }
        match ext {
            "jsonc" => format!("{{\n{out}}}\n"),
            _ => out,
        }
    }

    /// `bug-clean-merge-moves-a-json-key-when`: every pair of one-key edits
    /// (rename, add, delete). Where git's line merge is clean, the keys stand
    /// in git's order; and so they do when both sides add a line elsewhere.
    #[test]
    fn keys_stand_where_git_puts_them() {
        type Merge = fn(&str, &str, &str) -> Structured;
        let formats: [(&str, Merge); 3] = [
            ("jsonc", jsonc::merge),
            ("yaml", yaml::merge),
            ("toml", toml::merge),
        ];
        let base = ["m", "deps", "z", "c", "q", "a"].map(String::from).to_vec();
        let edits = |mark: char| {
            let mut all = Vec::new();
            for i in 0..=base.len() {
                let mut add = base.clone();
                add.insert(i, format!("new{mark}"));
                all.push(add);
                if i < base.len() && base[i] != "deps" {
                    let (mut rename, mut delete) = (base.clone(), base.clone());
                    rename[i].push(mark);
                    delete.remove(i);
                    all.extend([rename, delete]);
                }
            }
            all
        };
        for (ext, merge) in formats {
            let b = blocks(ext, &base, &[]);
            let mut compared = 0;
            for o in edits('O') {
                for t in edits('T') {
                    let text = |keys: &[String], own: &[&str]| blocks(ext, keys, own);
                    let (ours, theirs) = (text(&o, &[]), text(&t, &[]));
                    let git = merge_lines(&b, &ours, &theirs, &Labels::default());
                    if !git.is_clean() {
                        continue;
                    }
                    let Structured::Clean(got) = merge(&b, &ours, &theirs) else {
                        continue;
                    };
                    assert_eq!(got, git.text, "{ext}, ours:\n{ours}theirs:\n{theirs}");
                    let (ours, theirs) = (text(&o, &["x"]), text(&t, &["y"]));
                    let Structured::Clean(both) = merge(&b, &ours, &theirs) else {
                        panic!("{ext}, ours:\n{ours}theirs:\n{theirs}");
                    };
                    let added = |l: &&str| {
                        !["\"x\": 1,", "x: 1", "x = 1", "\"y\": 1,", "y: 1", "y = 1"]
                            .contains(&l.trim())
                    };
                    let both: Vec<&str> = both.lines().filter(added).collect();
                    assert_eq!(both, got.lines().collect::<Vec<_>>(), "{ext}");
                    compared += 1;
                }
            }
            assert!(compared > 120, "{ext}: {compared}");
        }
    }

    fn leaf<'a>(key: &str, text: &'a str) -> Entry<'a> {
        Entry {
            key: key.to_owned(),
            text,
            body: None,
        }
    }

    fn body<'a>(members: Vec<Entry<'a>>) -> Body<'a> {
        Body {
            head: "",
            members,
            tail: "",
        }
    }

    fn any(_: &str, _: &Entry<'_>) -> bool {
        true
    }

    #[test]
    fn theirs_additions_follow_ours_at_the_same_place() {
        let b = body(vec![leaf("a", "a\n"), leaf("z", "z\n")]);
        let o = body(vec![leaf("a", "a\n"), leaf("o", "o\n"), leaf("z", "z\n")]);
        let t = body(vec![
            leaf("t0", "t0\n"),
            leaf("a", "a\n"),
            leaf("t", "t\n"),
            leaf("z", "z\n"),
            leaf("t2", "t2\n"),
        ]);
        let (text, keys) = merge_body(Some(&b), &o, &t, &any).unwrap();
        assert_eq!(text, "t0\na\no\nt\nz\nt2\n");
        assert_eq!(keys, ["t0", "a", "o", "t", "z", "t2"]);
    }

    fn keys(text: &str) -> Vec<Entry<'_>> {
        text.split_inclusive('\n')
            .map(|l| leaf(&l[..1].to_lowercase(), l))
            .collect()
    }

    /// yonk-mgsu: the order follows theirs only when theirs alone moved
    /// keys; the merged entries never depend on which order leads.
    #[test]
    fn order_follows_the_side_that_moved_keys() {
        // (base, ours, theirs, merged): one key per line, keyed by its
        // first letter.
        for (b, o, t, want) in [
            // Theirs moved c up: theirs' order, ours' edit kept.
            ("a\nb\nc\n", "a\nB\nc\n", "a\nc\nb\n", "a\nc\nB\n"),
            // The same, mirrored: ours moved it.
            ("a\nb\nc\n", "a\nc\nb\n", "a\nB\nc\n", "a\nc\nB\n"),
            // Theirs moved c and added d after it; ours added e after b.
            (
                "a\nb\nc\n",
                "a\nb\ne\nc\n",
                "a\nc\nd\nb\n",
                "a\nc\nd\nb\ne\n",
            ),
            // Theirs moved c up and ours removed a: still theirs' order.
            ("a\nb\nc\n", "b\nc\n", "a\nc\nb\n", "c\nb\n"),
            // A key ours removed does not count as a move by theirs.
            ("a\nb\nc\n", "a\nc\n", "a\nb\nc\nd\n", "a\nc\nd\n"),
            // Both moved keys, differently: ours' order, as before.
            ("a\nb\nc\n", "b\na\nc\n", "a\nc\nb\n", "b\na\nc\n"),
            // Neither moved: ours' order, theirs' additions after ours'.
            ("a\nz\n", "a\no\nz\n", "a\nt\nz\n", "a\no\nt\nz\n"),
        ] {
            let (bb, ob, tb) = (body(keys(b)), body(keys(o)), body(keys(t)));
            let (text, k) = merge_body(Some(&bb), &ob, &tb, &any).unwrap();
            assert_eq!(text, want, "{b:?} {o:?} {t:?}");
            let lower: Vec<String> = want.lines().map(|l| l[..1].to_lowercase()).collect();
            assert_eq!(k, lower, "{b:?} {o:?} {t:?}");
        }
        // A key changed differently on both sides conflicts whichever side
        // moved keys.
        let bb = body(keys("a\nb = 1\nc\n"));
        let ob = body(keys("a\nb = 2\nc\n"));
        let tb = body(keys("a\nc\nb = 3\n"));
        assert!(merge_body(Some(&bb), &ob, &tb, &any).is_err());
        assert!(merge_body(Some(&bb), &tb, &ob, &any).is_err());
    }

    #[test]
    fn conflicts() {
        let b = body(vec![leaf("a", "a = 1\n")]);
        let removed = body(vec![]);
        let changed_o = body(vec![leaf("a", "a = 2\n")]);
        let changed_t = body(vec![leaf("a", "a = 3\n")]);
        assert!(merge_body(Some(&b), &changed_o, &changed_t, &any).is_err());
        assert!(merge_body(Some(&b), &removed, &changed_t, &any).is_err());
        assert!(merge_body(Some(&b), &changed_o, &removed, &any).is_err());
        // Added on both sides, differently.
        assert!(merge_body(Some(&removed), &changed_o, &changed_t, &any).is_err());
        // Removed on both sides, or the same change: clean.
        assert_eq!(
            merge_body(Some(&b), &removed, &removed, &any).unwrap().0,
            ""
        );
        assert_eq!(
            merge_body(Some(&b), &changed_o, &changed_o, &any)
                .unwrap()
                .0,
            "a = 2\n"
        );
        // Head changed on both sides.
        let ho = Body {
            head: "# o\n",
            ..body(vec![])
        };
        let ht = Body {
            head: "# t\n",
            ..body(vec![])
        };
        assert!(merge_body(Some(&removed), &ho, &ht, &any).is_err());
    }

    #[test]
    fn leaf_changed_on_both_sides_merges_as_lines_when_the_check_passes() {
        let bt = "a = [\n  1,\n  2,\n  3,\n]\n";
        let ot = "a = [\n  0,\n  2,\n  3,\n]\n";
        let tt = "a = [\n  1,\n  2,\n  4,\n]\n";
        let (b, o, t) = (
            body(vec![leaf("a", bt)]),
            body(vec![leaf("a", ot)]),
            body(vec![leaf("a", tt)]),
        );
        assert_eq!(
            merge_body(Some(&b), &o, &t, &any).unwrap().0,
            "a = [\n  0,\n  2,\n  4,\n]\n"
        );
        let never = |_: &str, _: &Entry<'_>| false;
        assert!(merge_body(Some(&b), &o, &t, &never).is_err());
    }

    /// No merged fixture reformats anything: every line of `expected` is a
    /// line of ours or of theirs, as written (in JSON, give or take the
    /// trailing comma a new last member moves).
    #[test]
    fn fixtures_keep_formatting() {
        let dir = crate::test_support::manifest_dir().join("src/structured/fixtures");
        let mut checked = 0;
        for case in std::fs::read_dir(&dir).unwrap() {
            let case = case.unwrap().path();
            let read = |f: &str| std::fs::read_to_string(case.join(f)).unwrap();
            // Directories that group cases (`markdown/`, `xml/`) hold no
            // config files.
            let Ok(path) = std::fs::read_to_string(case.join("path")) else {
                continue;
            };
            let config = [".json", ".toml", ".yml", ".yaml"]
                .iter()
                .any(|e| path.trim().ends_with(e));
            if !config || !case.join("expected").exists() {
                continue;
            }
            let (ours, theirs) = (read("ours"), read("theirs"));
            let known: std::collections::HashSet<&str> = ours
                .lines()
                .chain(theirs.lines())
                .map(|l| l.strip_suffix(',').unwrap_or(l))
                .collect();
            for l in read("expected").lines() {
                let l = l.strip_suffix(',').unwrap_or(l);
                assert!(known.contains(l), "{case:?}: {l:?} is new");
            }
            checked += 1;
        }
        assert!(checked >= 4, "{checked}");
    }

    #[test]
    fn body_renders_back_and_finds_duplicate_keys() {
        let b = Body {
            head: "[t]\n",
            members: vec![leaf("a", "a = 1\n"), leaf("b", "b = 2\n")],
            tail: "\n",
        };
        assert_eq!(b.render(), "[t]\na = 1\nb = 2\n\n");
        assert!(!b.has_duplicate_keys());
        let dup = body(vec![leaf("a", "a = 1\n"), leaf("a", "\"a\" = 2\n")]);
        assert!(dup.has_duplicate_keys());
    }

    #[test]
    fn lines_strip_crlf() {
        assert_eq!(lines("a\r\nb\nc"), [(0, "a"), (3, "b"), (5, "c")]);
        assert!(lines("").is_empty());
    }
}

/// The merge against a model: files of a small keyed format, whose right
/// merge is known from the edits each side made.
#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::{
        collection::vec,
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestCaseError, TestRunner},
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

    // ---- The model. Every rendered line but blanks, `}` and `]` is unique
    // in its file, so the merge can be checked line by line.

    /// The last part of a key's path names its kind: `m`, `n` are maps, `l`
    /// is a list and the rest are scalars.
    #[derive(Clone, PartialEq, Debug)]
    struct Node {
        key: String,
        blank: bool,
        comment: Option<u8>,
        val: Val,
    }

    #[derive(Clone, PartialEq, Debug)]
    enum Val {
        Scalar(u8),
        List([u8; 5]),
        /// The members, and a comment after the last one.
        Map(Vec<Node>, Option<u8>),
    }

    #[derive(Clone, PartialEq, Debug)]
    struct Doc {
        head: Option<u8>,
        members: Vec<Node>,
        tail: Option<u8>,
    }

    /// The names a map can hold: at most two levels of maps.
    fn names(prefix: &str) -> &'static [&'static str] {
        match prefix {
            "" => &["a", "b", "c", "d", "l", "m", "n"],
            "m." => &["a", "b", "l", "m"],
            _ => &["a", "b", "l"],
        }
    }

    /// `0` is no comment.
    fn comment(v: u8) -> Option<u8> {
        (v % 4).checked_sub(1)
    }

    impl Node {
        fn new(prefix: &str, name: &str, seed: u8) -> Self {
            let key = format!("{prefix}{name}");
            let val = match name {
                "m" | "n" => {
                    let inner = format!("{key}.");
                    let members = names(&inner).iter().map(|n| Node::new(&inner, n, seed));
                    Val::Map(members.collect(), comment(seed / 4))
                }
                "l" => Val::List([0, 1, 2, 3, 4].map(|i| (seed + i) % 4)),
                _ => Val::Scalar(seed % 4),
            };
            Node {
                key,
                blank: seed % 3 == 0,
                comment: comment(seed),
                val,
            }
        }

        fn render(&self, pad: usize, out: &mut String) {
            let (key, p) = (&self.key, " ".repeat(pad));
            if self.blank {
                out.push('\n');
            }
            if let Some(c) = self.comment {
                *out += &format!("{p}# {key}.c{c}\n");
            }
            match &self.val {
                Val::Scalar(v) => *out += &format!("{p}{key} = {key}.v{v}\n"),
                Val::List(slots) => {
                    *out += &format!("{p}{key} = [\n");
                    for (i, v) in slots.iter().enumerate() {
                        *out += &format!("{p}  {key}.s{i}.v{v},\n");
                    }
                    *out += &format!("{p}]\n");
                }
                Val::Map(members, tail) => {
                    *out += &format!("{p}{key} {{\n");
                    for m in members {
                        m.render(pad + 2, out);
                    }
                    if let Some(t) = tail {
                        *out += &format!("{p}  # {key}.t{t}\n");
                    }
                    *out += &format!("{p}}}\n");
                }
            }
        }
    }

    impl Doc {
        /// Every kind of entry at every level. `c` and `d` are left for the
        /// sides to add.
        fn full() -> Self {
            let top = names("").iter().filter(|n| !matches!(**n, "c" | "d"));
            Doc {
                head: Some(0),
                members: top.map(|n| Node::new("", n, 1)).collect(),
                tail: Some(0),
            }
        }

        // The tail comment always comes last. A side that appends a key after
        // it turns it into that key's comment, and two such sides write it
        // twice; that is for the formats to refuse (`comments_multiplied` in
        // `toml.rs`), as this core cannot see it.
        fn render(&self) -> String {
            let mut out = String::new();
            if let Some(h) = self.head {
                out += &format!("%head.v{h}\n");
            }
            for m in &self.members {
                m.render(0, &mut out);
            }
            if let Some(t) = self.tail {
                out += &format!("# tail.v{t}\n");
            }
            out
        }
    }

    // ---- The generator.

    #[derive(Clone, Copy, Debug)]
    enum Edit {
        /// Delete a key, or insert it if it is absent.
        Toggle,
        Value,
        /// Change one line of the map's list.
        Slot,
        Comment,
        Blank,
        Swap,
        Head,
        Tail,
    }

    #[derive(Clone, Debug)]
    struct Op {
        edit: Edit,
        /// Picks the map to edit.
        level: usize,
        at: Index,
        to: Index,
        value: u8,
    }

    fn ops(edits: Vec<Edit>, max: usize) -> impl Strategy<Value = Vec<Op>> + Clone {
        let op = (
            select(edits),
            0usize..60,
            any::<Index>(),
            any::<Index>(),
            0u8..16,
        );
        let op = op.prop_map(|(edit, level, at, to, value)| Op {
            edit,
            level,
            at,
            to,
            value,
        });
        vec(op, 0..max)
    }

    impl Op {
        fn apply(&self, doc: &mut Doc) {
            match self.edit {
                Edit::Head => doc.head = comment(self.value),
                Edit::Tail => doc.tail = comment(self.value),
                _ => self.apply_to(&mut doc.members, "", self.level),
            }
        }

        fn apply_to(&self, members: &mut Vec<Node>, prefix: &str, level: usize) {
            let maps = members
                .iter_mut()
                .filter(|m| matches!(m.val, Val::Map(..)))
                .collect::<Vec<_>>();
            let choices = maps.len() + 1;
            if let Some(m) = maps.into_iter().nth(level % choices) {
                if let Val::Map(inner, _) = &mut m.val {
                    return self.apply_to(inner, &format!("{}.", m.key), level / choices);
                }
            }
            if let Edit::Toggle = self.edit {
                let name = self.at.get(names(prefix));
                let key = format!("{prefix}{name}");
                match members.iter().position(|m| m.key == key) {
                    Some(i) => drop(members.remove(i)),
                    None => members.insert(
                        self.to.index(members.len() + 1),
                        Node::new(prefix, name, self.value),
                    ),
                }
                return;
            }
            if members.is_empty() {
                return;
            }
            let (mut at, to) = (self.at.index(members.len()), self.to.index(members.len()));
            if let Edit::Slot = self.edit {
                let list = members.iter().position(|m| matches!(m.val, Val::List(_)));
                at = list.unwrap_or(at);
            }
            let m = &mut members[at];
            match self.edit {
                Edit::Value | Edit::Slot => match &mut m.val {
                    Val::Scalar(v) => *v = self.value % 4,
                    Val::List(slots) => slots[self.to.index(5)] = self.value % 4,
                    Val::Map(_, tail) => *tail = comment(self.value),
                },
                Edit::Comment => m.comment = comment(self.value),
                Edit::Blank => m.blank = !m.blank,
                _ => members.swap(at, to),
            }
        }
    }

    /// A base and two edited versions of it.
    fn versions() -> impl Strategy<Value = [Doc; 3]> {
        use Edit::*;
        let base = ops(
            vec![Toggle, Toggle, Toggle, Value, Comment, Blank, Swap, Tail],
            16,
        );
        let side = ops(
            vec![
                Toggle, Toggle, Toggle, Value, Value, Slot, Slot, Slot, Comment, Blank, Swap, Swap,
                Head, Tail,
            ],
            8,
        );
        (base, side.clone(), side).prop_map(|(b, o, t)| {
            let edited = |doc: &Doc, ops: &[Op]| {
                let mut doc = doc.clone();
                ops.iter().for_each(|op| op.apply(&mut doc));
                doc
            };
            let base = edited(&Doc::full(), &b);
            let (ours, theirs) = (edited(&base, &o), edited(&base, &t));
            [base, ours, theirs]
        })
    }

    // ---- A parser for the rendered format, as a caller of the merge has.

    /// `None` on anything the format does not allow, repeated keys included.
    fn parse(text: &str) -> Option<Body<'_>> {
        if !text.is_empty() && !text.ends_with('\n') {
            return None;
        }
        let ls = lines(text);
        let mut i = usize::from(text.starts_with('%'));
        let head = &text[..offset(text, &ls, i)];
        let (members, tail) = members(text, &ls, &mut i, false)?;
        let body = Body {
            head,
            members,
            tail: &text[tail..],
        };
        (!body.has_duplicate_keys()).then_some(body)
    }

    fn offset(text: &str, ls: &[(usize, &str)], i: usize) -> usize {
        ls.get(i).map_or(text.len(), |l| l.0)
    }

    /// The entries from line `i` to the end of their map (past its `}`), and
    /// where the comments and blank lines after the last one start.
    fn members<'a>(
        text: &'a str,
        ls: &[(usize, &'a str)],
        i: &mut usize,
        nested: bool,
    ) -> Option<(Vec<Entry<'a>>, usize)> {
        let mut out = Vec::new();
        let mut start = offset(text, ls, *i);
        while let Some((_, l)) = ls.get(*i) {
            *i += 1;
            let l = l.trim_start_matches(' ');
            if l.is_empty() || l.starts_with("# ") {
                continue;
            }
            if l == "}" {
                return nested.then_some((out, start));
            }
            let (key, body) = if let Some(key) = l.strip_suffix(" {") {
                let head = &text[start..offset(text, ls, *i)];
                let (members, tail) = members(text, ls, i, true)?;
                let tail = &text[tail..offset(text, ls, *i)];
                let body = Body {
                    head,
                    members,
                    tail,
                };
                if body.has_duplicate_keys() {
                    return None;
                }
                (key, Some(body))
            } else if let Some(key) = l.strip_suffix(" = [") {
                loop {
                    let l = ls.get(*i)?.1.trim_start_matches(' ');
                    *i += 1;
                    if l == "]" {
                        break;
                    }
                    l.strip_suffix(',')?;
                }
                (key, None)
            } else {
                (l.split_once(" = ")?.0, None)
            };
            let end = offset(text, ls, *i);
            out.push(Entry {
                key: key.to_owned(),
                text: &text[start..end],
                body,
            });
            start = end;
        }
        (!nested).then_some((out, start))
    }

    fn ok(text: &str, ours: &Entry<'_>) -> bool {
        parse(text).is_some_and(|d| {
            d.head.is_empty()
                && d.tail.is_empty()
                && d.members.len() == 1
                && d.members[0].key == ours.key
                && d.members[0].body.is_some() == ours.body.is_some()
        })
    }

    /// The merged text and its top-level keys; `None` is a conflict.
    fn merge(b: &str, o: &str, t: &str) -> Option<(String, Vec<String>)> {
        let [b, o, t] = [b, o, t].map(|s| parse(s).unwrap_or_else(|| panic!("unparsed:\n{s}")));
        let (text, keys) = merge_body(Some(&b), &o, &t, &ok).ok()?;
        Some((text, keys.into_iter().map(str::to_owned).collect()))
    }

    fn keys_of(members: &[Entry<'_>]) -> Vec<String> {
        members.iter().map(|m| m.key.clone()).collect()
    }

    // ---- The oracle, from the model alone.

    #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
    enum Verdict {
        Clean,
        /// Different edits inside one leaf: the line merge may join them, or
        /// refuse them for being too close.
        Either,
        Conflict,
    }
    use Verdict::{Clean, Conflict as Refused, Either};

    /// One value that cannot merge with another. `b` is `None` when the entry
    /// it is part of is not in base.
    fn atom<T: PartialEq>(b: Option<T>, o: T, t: T) -> Verdict {
        let both_changed = b.is_none_or(|b| o != b && t != b);
        if o != t && both_changed {
            Refused
        } else {
            Clean
        }
    }

    fn find<'n>(members: &'n [Node], key: &str) -> Option<&'n Node> {
        members.iter().find(|m| m.key == key)
    }

    fn verdict_of_members(b: &[Node], o: &[Node], t: &[Node]) -> Verdict {
        let keys: BTreeSet<&str> = [b, o, t].into_iter().flatten().map(|n| &*n.key).collect();
        keys.into_iter()
            .map(|k| verdict_of_entry(find(b, k), find(o, k), find(t, k)))
            .max()
            .unwrap_or(Clean)
    }

    fn verdict_of_entry(b: Option<&Node>, o: Option<&Node>, t: Option<&Node>) -> Verdict {
        if o == t || o == b || t == b {
            return Clean;
        }
        let (Some(o), Some(t)) = (o, t) else {
            return Refused;
        };
        if let (Val::Map(om, ot), Val::Map(tm, tt)) = (&o.val, &t.val) {
            let (bm, bt) = match b.map(|b| &b.val) {
                Some(Val::Map(m, t)) => (&m[..], Some(*t)),
                _ => (&[][..], None),
            };
            let head = |n: &Node| (n.blank, n.comment);
            return atom(b.map(head), head(o), head(t))
                .max(atom(bt, *ot, *tt))
                .max(verdict_of_members(bm, om, tm));
        }
        let Some(b) = b else {
            return Refused;
        };
        let value = match (&b.val, &o.val, &t.val) {
            (Val::Scalar(b), Val::Scalar(o), Val::Scalar(t)) => atom(Some(b), o, t),
            (Val::List(b), Val::List(o), Val::List(t)) => (0..5)
                .map(|i| atom(Some(b[i]), o[i], t[i]))
                .max()
                .unwrap_or(Clean),
            _ => unreachable!("a key's name fixes its kind"),
        };
        value
            .max(atom(Some(b.comment), o.comment, t.comment))
            .max(Either)
    }

    fn verdict(b: &Doc, o: &Doc, t: &Doc) -> Verdict {
        atom(Some(b.head), o.head, t.head)
            .max(atom(Some(b.tail), o.tail, t.tail))
            .max(verdict_of_members(&b.members, &o.members, &t.members))
    }

    /// Whether `side` moved keys all three versions share.
    fn moved(b: &[Node], side: &[Node], other: &[Node]) -> bool {
        let shared = |m: &[Node]| -> Vec<String> {
            m.iter()
                .map(|n| n.key.clone())
                .filter(|k| [b, side, other].iter().all(|v| find(v, k).is_some()))
                .collect()
        };
        shared(b) != shared(side)
    }

    /// At every level, the keys of the side that leads keep their order.
    fn check_order(
        b: &[Node],
        o: &[Node],
        t: &[Node],
        merged: &[Entry<'_>],
    ) -> Result<(), TestCaseError> {
        let lead = if moved(b, t, o) && !moved(b, o, t) {
            t
        } else {
            o
        };
        let mut got = keys_of(merged);
        let mut want: Vec<String> = lead.iter().map(|n| n.key.clone()).collect();
        want.retain(|k| got.contains(k));
        got.retain(|k| find(lead, k).is_some());
        prop_assert_eq!(got, want, "order");
        for m in merged {
            let inner = |v| match find(v, &m.key).map(|n| &n.val) {
                Some(Val::Map(inner, _)) => Some(&inner[..]),
                _ => None,
            };
            if let (Some(body), Some(o), Some(t)) = (&m.body, inner(o), inner(t)) {
                check_order(inner(b).unwrap_or(&[]), o, t, &body.members)?;
            }
        }
        Ok(())
    }

    /// How often each line that names a key or a value occurs.
    fn counts(text: &str) -> HashMap<&str, usize> {
        let mut out = HashMap::new();
        for l in text.lines() {
            if !matches!(l.trim(), "" | "}" | "]") {
                *out.entry(l).or_default() += 1;
            }
        }
        out
    }

    /// Every line one side added or changed is there once, every line a side
    /// removed is gone, and nothing else is there.
    fn check_lines(b: &str, o: &str, t: &str, merged: &str) -> Result<(), TestCaseError> {
        let [b, o, t, merged] = [b, o, t, merged].map(counts);
        for v in [&b, &o, &t] {
            prop_assert!(v.values().all(|n| *n == 1), "generator repeats a line");
        }
        for l in [&b, &o, &t, &merged].into_iter().flat_map(HashMap::keys) {
            let (in_o, in_t) = (o.contains_key(l), t.contains_key(l));
            let want = if in_o == in_t {
                in_o
            } else {
                !b.contains_key(l)
            };
            let got = merged.get(l).copied().unwrap_or(0);
            prop_assert_eq!(got, usize::from(want), "line {:?}", l);
        }
        Ok(())
    }

    fn check_render(body: &Body<'_>, text: &str) -> Result<(), TestCaseError> {
        prop_assert_eq!(body.render(), text);
        for m in &body.members {
            if let Some(inner) = &m.body {
                check_render(inner, m.text)?;
            }
        }
        Ok(())
    }

    /// How many cases reached a path, so a test cannot pass vacuously.
    #[derive(Default)]
    struct Seen(Cell<u32>);

    impl Seen {
        fn add(&self, yes: bool) {
            self.0.set(self.0.get() + u32::from(yes));
        }
    }

    #[test]
    fn merges_keep_every_one_sided_change() {
        let seen: [(&str, Seen); 6] = [
            "clean, both sides changed",
            "conflict",
            "clean, one leaf changed on both sides",
            "clean, one map changed on both sides",
            "clean, only theirs moved keys",
            "clean, key only theirs added",
        ]
        .map(|name| (name, Seen::default()));
        TestRunner::new(config())
            .run(&versions(), |docs| {
                let [b, o, t] = &docs;
                let texts = docs.each_ref().map(Doc::render);
                let [bs, os, ts] = texts.each_ref().map(String::as_str);
                for s in [bs, os, ts] {
                    let body = parse(s);
                    prop_assert!(body.is_some(), "unparsed:\n{}", s);
                    check_render(&body.unwrap(), s)?;
                }
                for (x, doc) in [(os, o), (ts, t)] {
                    let keys = doc.members.iter().map(|m| m.key.clone()).collect();
                    let want = Some((x.to_owned(), keys));
                    prop_assert_eq!(&merge(bs, x, bs), &want, "only ours changed");
                    prop_assert_eq!(&merge(bs, bs, x), &want, "only theirs changed");
                    prop_assert_eq!(&merge(bs, x, x), &want, "the same change");
                }

                let want = verdict(b, o, t);
                let results = [merge(bs, os, ts), merge(bs, ts, os)];
                prop_assert_eq!(results[0].is_some(), results[1].is_some(), "swapped sides");
                let clean = results[0].is_some();
                match want {
                    Clean => prop_assert!(clean, "false conflict"),
                    Refused => prop_assert!(!clean, "false clean merge: {:?}", results[0]),
                    Either => (),
                }
                for (result, o, t) in [(&results[0], o, t), (&results[1], t, o)] {
                    let Some((text, keys)) = result else { continue };
                    check_lines(bs, os, ts, text)?;
                    // Parsing also refuses a key repeated at any level.
                    let body = parse(text);
                    prop_assert!(body.is_some(), "unparsed merge:\n{}", text);
                    let body = body.unwrap();
                    prop_assert_eq!(&keys_of(&body.members), keys);
                    check_order(&b.members, &o.members, &t.members, &body.members)?;
                }

                let map_on_both = b.members.iter().any(|n| {
                    let (o, t) = (find(&o.members, &n.key), find(&t.members, &n.key));
                    matches!(n.val, Val::Map(..)) && o != t && o != Some(n) && t != Some(n)
                });
                let added = |n: &Node| {
                    find(&b.members, &n.key).is_none() && find(&o.members, &n.key).is_none()
                };
                let reached = [
                    clean && o != b && t != b && o != t,
                    !clean,
                    clean && want == Either,
                    clean && map_on_both,
                    clean
                        && moved(&b.members, &t.members, &o.members)
                        && !moved(&b.members, &o.members, &t.members),
                    clean && t.members.iter().any(added),
                ];
                seen.iter().zip(reached).for_each(|(s, yes)| s.1.add(yes));
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        for (name, n) in &seen {
            assert!(n.0.get() >= 10, "{name}: only {} cases", n.0.get());
        }
    }

    /// Three different versions of one value, or of an entry that one of them
    /// lacks, are a conflict and never one side's value.
    #[test]
    fn divergent_values_conflict() {
        for template in [
            "a = V\n",
            "l = [\n  x,\n  V,\n  y,\n]\n",
            "# V\na = 1\n",
            "%V\na = 1\n",
            "a = 1\n# V\n",
            "# V\nm {\n}\n",
            "m {\n  a = 1\n  # V\n}\n",
            "m {\n  n {\n    b = 1\n    a = V\n  }\n}\n",
        ] {
            let versions = ["", "1", "2", "3"].map(|v| match v {
                "" => String::new(), // not there: deleted, or added by the others
                v => template.replace('V', v),
            });
            for b in &versions {
                for o in versions.iter().filter(|o| *o != b) {
                    for t in versions.iter().filter(|t| *t != b && *t != o) {
                        assert_eq!(merge(b, o, t), None, "{b:?} {o:?} {t:?}");
                    }
                }
            }
        }
        // A scalar in base that one side turned into a map.
        let (b, o) = ("m = 1\n", "m {\n  a = 1\n}\n");
        for t in ["m = 2\n", "m {\n  a = 2\n}\n", ""] {
            assert_eq!(merge(b, o, t), None, "{t:?}");
            assert_eq!(merge(b, t, o), None, "{t:?}");
        }
    }

    /// One entry per line, keyed by its first two characters, some with a
    /// body. Keys may repeat, which callers refuse, so only panics count.
    fn loose(text: &str) -> Body<'_> {
        let leaf = |text, n| Entry {
            key: str::chars(text).take(n).collect(),
            text,
            body: None,
        };
        let members = text.split_inclusive('\n').map(|l| {
            let first = l.chars().next().map_or(0, char::len_utf8);
            let (head, rest) = l.split_at(first);
            let body = (l.len() % 3 == 0).then(|| Body {
                head,
                members: vec![leaf(rest, 1)],
                tail: "",
            });
            Entry { body, ..leaf(l, 2) }
        });
        Body {
            head: "",
            members: members.collect(),
            tail: "",
        }
    }

    #[derive(Clone, Debug)]
    enum Damage {
        Truncate(Index),
        Insert(Index, &'static str),
        Repeat(Index),
    }

    impl Damage {
        fn apply(&self, text: &mut String) {
            let boundary = |at: &Index| {
                let mut i = at.index(text.len() + 1);
                while !text.is_char_boundary(i) {
                    i -= 1;
                }
                i
            };
            match self {
                Damage::Truncate(at) => text.truncate(boundary(at)),
                Damage::Insert(at, garbage) => text.insert_str(boundary(at), garbage),
                Damage::Repeat(at) => {
                    let mut ls: Vec<&str> = text.split_inclusive('\n').collect();
                    if !ls.is_empty() {
                        let i = at.index(ls.len());
                        ls.insert(i, ls[i]);
                        *text = ls.concat();
                    }
                }
            }
        }
    }

    #[test]
    fn damaged_inputs_never_panic() {
        let garbage = select(vec![
            "é", "\r", "\r\n", "\n", "{", "}\n", "[", "]", "#", "%", " = ", ",", "\0",
        ]);
        let damage = prop_oneof![
            1 => any::<Index>().prop_map(Damage::Truncate),
            4 => (any::<Index>(), garbage).prop_map(|(at, g)| Damage::Insert(at, g)),
            2 => any::<Index>().prop_map(Damage::Repeat),
        ];
        let (parsed, clean, refused) = (Seen::default(), Seen::default(), Seen::default());
        TestRunner::new(config())
            .run(&(versions(), vec(damage, 1..5)), |(docs, damage)| {
                let [b, o, t] = docs.each_ref().map(Doc::render);
                let mut bad = o.clone();
                damage.iter().for_each(|d| d.apply(&mut bad));

                for (start, l) in lines(&bad) {
                    prop_assert!(bad[start..].starts_with(l));
                }
                let body = parse(&bad);
                parsed.add(body.is_some());
                if let Some(body) = body {
                    check_render(&body, &bad)?;
                }
                let [b, o, t, bad_body] = [&b, &o, &t, &bad].map(|s| loose(s));
                check_render(&bad_body, &bad)?;
                for (b, o, t) in [
                    (&bad_body, &o, &t),
                    (&b, &bad_body, &t),
                    (&b, &o, &bad_body),
                ] {
                    for accept in [true, false] {
                        let result = merge_body(Some(b), o, t, &|_, _| accept);
                        clean.add(result.is_ok());
                        refused.add(result.is_err());
                    }
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        for (name, n) in [("parsed", parsed), ("clean", clean), ("refused", refused)] {
            assert!(n.0.get() >= 10, "{name}: only {} cases", n.0.get());
        }
    }
}
