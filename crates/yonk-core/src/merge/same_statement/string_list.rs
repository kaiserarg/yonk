//! Items both sides inserted into one comma-separated list inside one string
//! literal (bead yonk-bfca).
//!
//! A help text that lists the valid values of a flag (prometheus'
//! `--enable-feature`: `"... Valid options: a, b, c. See ..."`) is one string
//! token, so two branches that each add a feature to it conflict in the token
//! merge (`super::merge_tokens`) as well as in the line merge. Here such a
//! conflict merges when it is nothing but that:
//!
//! - base, ours and theirs are the same tokens except one string literal,
//!   with the same quotes (never a Python triple-quoted string);
//! - inside it, each side kept every base word, in order, and only inserted
//!   whole items: words `name, ` (one `, ` after a name with no whitespace,
//!   quote, backslash, `$`, `{`, `}`, `%` or comma) before a base word;
//! - the list is a list: base holds at least two items, and every insertion
//!   sits next to one (before an item or after one);
//! - no item is new on both sides except one both inserted the very same way
//!   at the same place (taken once), and no inserted word is a base word (the
//!   alignment is then unique);
//! - where both sides inserted different items at the same place, the order
//!   is only known when the list is sorted there: the base items around the
//!   place and each side's items are in ascending order, and the result is
//!   their sorted union. Otherwise it stays a conflict.
//!
//! Anything else returns `None`, and the conflict stays.

use std::collections::HashSet;

use super::{tokens, Kind};
use crate::Language;

/// Characters an inserted item may not hold: quotes and escapes (they could
/// end or change the literal), interpolation and format directives (they
/// change what the string does), and the separator itself.
const UNSAFE: &[char] = &['"', '\'', '`', '\\', '$', '{', '}', '%', ','];

/// Merge one conflicting line (`base`, `ours`, `theirs`, each one
/// statement) whose only difference is items inserted into a list inside
/// one string literal. `None` unless it qualifies (see the module doc).
pub(super) fn merge(base: &str, ours: &str, theirs: &str, lang: Language) -> Option<String> {
    let b = tokens(base, lang)?;
    let o = tokens(ours, lang)?;
    let t = tokens(theirs, lang)?;
    if b.len() != o.len() || b.len() != t.len() {
        return None;
    }
    // The one token that differs.
    let mut at = None;
    for (k, ((x, y), z)) in b.iter().zip(&o).zip(&t).enumerate() {
        if x.0 != y.0 || x.0 != z.0 {
            if at.is_some() {
                return None;
            }
            at = Some(k);
        }
    }
    let k = at?;
    let (q, bs) = literal(b[k])?;
    let (qo, os) = literal(o[k])?;
    let (qt, ts) = literal(t[k])?;
    if q != qo || q != qt {
        return None;
    }
    let inner = merge_items(bs, os, ts)?;
    let mut out = String::with_capacity(ours.len() + theirs.len() - base.len().min(ours.len()));
    for (n, tok) in b.iter().enumerate() {
        if n == k {
            out.push(q);
            out.push_str(&inner);
            out.push(q);
        } else {
            out.push_str(tok.0);
        }
    }
    // The result must still be the same tokens around one string.
    let again = tokens(&out, lang)?;
    (again.len() == b.len() && literal(again[k]).is_some()).then_some(out)
}

/// The quote and contents of a string literal token. `None` for any other
/// token and for a Python triple-quoted string.
fn literal(tok: (&str, Kind)) -> Option<(char, &str)> {
    let s = tok.0;
    let q = s.chars().next()?;
    if !matches!(q, '"' | '\'' | '`') || s.len() < 2 || !s.ends_with(q) {
        return None;
    }
    if s.len() >= 6 && s.starts_with(&s[..1].repeat(3)) {
        return None;
    }
    Some((q, &s[1..s.len() - 1]))
}

/// `s` as words: a run of non-whitespace and the whitespace after it (a
/// leading run of whitespace is a word of its own).
fn words(s: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut start, mut space) = (0, false);
    for (i, c) in s.char_indices() {
        if c.is_whitespace() {
            space = true;
        } else if space {
            out.push(&s[start..i]);
            (start, space) = (i, false);
        }
    }
    if start < s.len() {
        out.push(&s[start..]);
    }
    out
}

/// The name of a list item word `name, `.
fn item(word: &str) -> Option<&str> {
    let name = word.strip_suffix(", ")?;
    let ok = !name.is_empty() && !name.contains(char::is_whitespace) && !name.contains(UNSAFE);
    ok.then_some(name)
}

/// One side's insertions: runs of item words, each with the index of the
/// base word it comes before. `None` unless `side` is `base` with only item
/// words inserted, none of them a base word, none after the last word.
fn insertions<'a>(base: &[&str], side: &[&'a str]) -> Option<Vec<(usize, Vec<&'a str>)>> {
    let mut runs: Vec<(usize, Vec<&'a str>)> = Vec::new();
    let mut k = 0;
    for &w in side {
        if k < base.len() && w == base[k] {
            k += 1;
            continue;
        }
        if k == base.len() || base.contains(&w) {
            return None;
        }
        item(w)?;
        match runs.last_mut() {
            Some((g, ws)) if *g == k => ws.push(w),
            _ => runs.push((k, vec![w])),
        }
    }
    (k == base.len()).then_some(runs)
}

/// Merge the contents of the three literals (see the module doc).
fn merge_items(b: &str, o: &str, t: &str) -> Option<String> {
    let bw = words(b);
    if bw.iter().filter(|w| item(w).is_some()).count() < 2 {
        return None;
    }
    let ro = insertions(&bw, &words(o))?;
    let rt = insertions(&bw, &words(t))?;
    if ro.is_empty() || rt.is_empty() {
        return None;
    }
    // Every insertion next to a list item.
    let listed = |g: usize| item(bw[g]).is_some() || (g > 0 && item(bw[g - 1]).is_some());
    if !ro.iter().chain(&rt).all(|(g, _)| listed(*g)) {
        return None;
    }
    // An item new on both sides only as the same run at the same place.
    let new_ours: HashSet<&str> = ro.iter().flat_map(|r| r.1.iter().copied()).collect();
    for (g, ws) in &rt {
        let same = ro.iter().any(|(go, wo)| go == g && wo == ws);
        if !same && ws.iter().any(|w| new_ours.contains(w)) {
            return None;
        }
    }
    let mut out = String::with_capacity(o.len() + t.len());
    let (mut ro, mut rt) = (ro.iter().peekable(), rt.iter().peekable());
    for (g, w) in bw.iter().enumerate() {
        let x = ro.next_if(|r| r.0 == g).map(|r| r.1.as_slice());
        let y = rt.next_if(|r| r.0 == g).map(|r| r.1.as_slice());
        match (x, y) {
            (Some(x), Some(y)) if x == y => x.iter().for_each(|w| out.push_str(w)),
            (Some(x), Some(y)) => {
                let prev = g.checked_sub(1).map(|p| bw[p]);
                sorted_union(prev, w, x, y)?
                    .iter()
                    .for_each(|w| out.push_str(w));
            }
            (Some(x), None) | (None, Some(x)) => x.iter().for_each(|w| out.push_str(w)),
            (None, None) => {}
        }
        out.push_str(w);
    }
    Some(out)
}

/// Both sides' items inserted between base words `prev` and `next`, in
/// sorted order, when the list is sorted there: `prev` and `next` are items,
/// each side's run is ascending, and the union fits strictly between them.
fn sorted_union<'a>(
    prev: Option<&str>,
    next: &str,
    x: &[&'a str],
    y: &[&'a str],
) -> Option<Vec<&'a str>> {
    let (lo, hi) = (item(prev?)?, item(next)?);
    let ascending = |ws: &[&str]| ws.windows(2).all(|p| item(p[0]) < item(p[1]));
    if !ascending(x) || !ascending(y) {
        return None;
    }
    let mut all: Vec<&str> = x.iter().chain(y).copied().collect();
    all.sort_unstable_by_key(|w| item(w));
    let first = item(all.first()?)?;
    let last = item(all.last()?)?;
    (ascending(&all) && lo < first && last < hi).then_some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEAD: &str =
        "\ta.Flag(\"enable-feature\", \"Comma separated feature names to enable. Valid options: ";
    const TAIL: &str = ". See the docs.\").\n";

    /// A Go line with the help text listing `items`.
    fn help(items: &str) -> String {
        format!("{HEAD}{items}{TAIL}")
    }

    fn go(b: &str, o: &str, t: &str) -> Option<String> {
        merge(b, o, t, Language::Go)
    }

    /// The prometheus shapes (170b889, 85782d1) and the other languages'.
    #[test]
    fn merges_items_both_sides_inserted() {
        let cases: &[(&str, &str, &str, &str, &str)] = &[
            (
                "170b889: same gap (sorted) plus another gap",
                "a, mem-snap, met-wal, p-step, q-cost, zstd",
                "a, mem-snap, met-default, met-wal, p-step, q-cost, zstd",
                "a, mem-snap, met-relabel, met-wal, p-step, p-utf8, q-cost, zstd",
                "a, mem-snap, met-default, met-relabel, met-wal, p-step, p-utf8, q-cost, zstd",
            ),
            (
                "85782d1: head of the list and the middle",
                "c-eval, mem-snap, met-wal, zstd",
                "c-eval, mem-snap, met-default, met-wal, zstd",
                "auto-rec, c-eval, mem-snap, met-wal, zstd",
                "auto-rec, c-eval, mem-snap, met-default, met-wal, zstd",
            ),
            (
                "both inserted the same item at the same place",
                "a, c, e, g",
                "a, b, c, e, f, g",
                "a, b, c, d, e, g",
                "a, b, c, d, e, f, g",
            ),
            (
                "several items in one run, before the last item",
                "a, b, z",
                "a, c, d, b, z",
                "a, b, x, y, z",
                "a, c, d, b, x, y, z",
            ),
        ];
        for (name, b, o, t, want) in cases {
            let (b, o, t) = (help(b), help(o), help(t));
            let line = crate::line::merge_lines(&b, &o, &t, &crate::line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(go(&b, &o, &t), Some(help(want)), "{name}");
        }
        // Python and TS, other quotes.
        let py = merge(
            "    p.add('--x', help='one of: a, b, c')\n",
            "    p.add('--x', help='one of: a, aa, b, c')\n",
            "    p.add('--x', help='one of: a, b, bb, c')\n",
            Language::Python,
        );
        assert_eq!(
            py.as_deref(),
            Some("    p.add('--x', help='one of: a, aa, b, bb, c')\n")
        );
        let ts = merge(
            "  log(`modes: a, b, c`);\n",
            "  log(`modes: new, a, b, c`);\n",
            "  log(`modes: a, b, other, c`);\n",
            Language::TypeScript,
        );
        assert_eq!(
            ts.as_deref(),
            Some("  log(`modes: new, a, b, other, c`);\n")
        );
    }

    /// Everything that is not a pure insertion of items, or whose order is
    /// not known, stays a conflict.
    #[test]
    fn refuses_anything_else() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "same gap, unsorted list",
                "a, m, c",
                "a, x, m, c",
                "a, b, m, c",
            ),
            (
                "same gap, a side's run unsorted",
                "a, m, z",
                "a, c, b, m, z",
                "a, n, m, z",
            ),
            (
                "same gap, not between the neighbours",
                "a, m, z",
                "a, m, b, z",
                "a, m, n, z",
            ),
            (
                "same gap, before the first item",
                "b, c, d",
                "a, b, c, d",
                "aa, b, c, d",
            ),
            (
                "one side removes an item",
                "a, b, c, d",
                "a, c, d",
                "a, b, x, c, d",
            ),
            (
                "one side renames an item",
                "a, b, c, d",
                "a, bb, c, d",
                "a, b, x, c, d",
            ),
            (
                "one side reorders",
                "a, b, c, d",
                "b, a, c, d",
                "a, b, x, c, d",
            ),
            (
                "same item, different places",
                "a, c, e",
                "a, b, c, e",
                "a, c, b, e",
            ),
            (
                "appended after the last word",
                "a, b, c",
                "a, b, x, c",
                "a, b, c, d",
            ),
            (
                "item with a quote",
                "a, b, c",
                "a, x\\\", b, c",
                "a, b, y, c",
            ),
            (
                "item with a format verb",
                "a, b, c",
                "a, %d, b, c",
                "a, b, y, c",
            ),
            (
                "item with interpolation",
                "a, b, c",
                "a, ${x}, b, c",
                "a, b, y, c",
            ),
            (
                "multi-word item",
                "a, b, c",
                "a, two words, b, c",
                "a, b, y, c",
            ),
            (
                "inserted word is a base word",
                "a, b, c",
                "a, b, b, c",
                "a, b, y, c",
            ),
            ("only one side inserted", "a, b, c", "a, x, b, c", "a, b, c"),
        ];
        for (name, b, o, t) in cases {
            assert_eq!(go(&help(b), &help(o), &help(t)), None, "{name}");
        }
        let refused: &[(&str, &str, &str, &str)] = &[
            (
                "another token changed too",
                "f(\"a, b, c\", 1)\n",
                "f(\"a, x, b, c\", 2)\n",
                "f(\"a, b, y, c\", 1)\n",
            ),
            (
                "not a list: one item in base",
                "f(\"Hello, world\")\n",
                "f(\"Hello, dear, world\")\n",
                "f(\"Hello, world, again\")\n",
            ),
            (
                "insertion away from the list",
                "f(\"see: a, b, c. Then more text here\")\n",
                "f(\"see: a, x, b, c. Then more text here\")\n",
                "f(\"see: a, b, c. Then more, text here\")\n",
            ),
            (
                "the list is outside a string (arguments)",
                "f(a, b, c)\n",
                "f(a, x, b, c)\n",
                "f(a, b, y, c)\n",
            ),
            (
                "different quotes",
                "f(\"a, b, c\")\n",
                "f('a, x, b, c')\n",
                "f(\"a, b, y, c\")\n",
            ),
        ];
        for (name, b, o, t) in refused {
            assert_eq!(go(b, o, t), None, "{name}");
        }
        assert_eq!(
            merge(
                "x = \"\"\"a, b, c\"\"\"\n",
                "x = \"\"\"a, x, b, c\"\"\"\n",
                "x = \"\"\"a, b, y, c\"\"\"\n",
                Language::Python,
            ),
            None,
            "triple-quoted string"
        );
    }
}
