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
//! there, past any keys the leading side added at the same place, so keys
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
    for e in other {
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
            at += 1;
        }
        out.insert(at, (k, v));
        prev = Some(k);
    }
    Ok(out)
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
