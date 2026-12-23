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
//! - if base already has a multi-word item between two separators, inserted
//!   items may also contain safe words separated by single spaces. Insertions
//!   then require a preceding separator, and sorting requires both neighbours
//!   to have known boundaries (including a separator before the left one);
//! - no item is new on both sides except one both inserted the very same way
//!   at the same place (taken once), no side inserted one item twice, and no
//!   inserted word is a base word (the alignment is then unique), also not one
//!   with prose attached (`c` when the list ends in `c.` or starts with `(c`);
//! - where both sides inserted different items at the same place, the order
//!   is only known when the list is sorted there: the base items around the
//!   place and each side's items are in ascending order, and the result is
//!   their sorted union. The item before the place must have a known start: a
//!   separator, `:`, `.` or the start of the string before it, and no prose
//!   attached. Otherwise it stays a conflict.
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
    safe_name(word.strip_suffix(", ")?)
}

fn inner(word: &str) -> Option<&str> {
    safe_name(word.strip_suffix(' ')?)
}

fn safe_name(name: &str) -> Option<&str> {
    let ok = !name.is_empty() && !name.contains(char::is_whitespace) && !name.contains(UNSAFE);
    ok.then_some(name)
}

/// A base word without the prose that may be attached to a list's first or
/// last item: `c` for `c.`, `c)`, `(c, ` and `mode=c, `.
fn bare(w: &str) -> &str {
    w.trim()
        .trim_end_matches([',', '.', ';', ':', '!', '?', ')', ']', '>'])
        .rsplit(['(', '[', '<', '=', ':'])
        .next()
        .unwrap_or("")
}

/// Only separators on both sides distinguish a phrase from surrounding prose.
fn multi_word(bw: &[&str]) -> bool {
    let mut start = None;
    for (i, w) in bw.iter().enumerate() {
        if item(w).is_some() {
            if start.is_some_and(|first| first < i) {
                return true;
            }
            start = Some(i + 1);
        } else if inner(w).is_none() {
            start = None;
        }
    }
    false
}

fn groups<'a>(run: &'a [&'a str]) -> Option<Vec<&'a [&'a str]>> {
    run.split_inclusive(|w| item(w).is_some())
        .map(|group| {
            let (last, prefix) = group.split_last()?;
            item(last)?;
            prefix.iter().all(|w| inner(w).is_some()).then_some(group)
        })
        .collect()
}

/// Align words first. Validate complete items once each run is known.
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
    let multi = multi_word(&bw);
    let listed = |g: usize| {
        let after = g > 0 && item(bw[g - 1]).is_some();
        after || (!multi && item(bw[g]).is_some())
    };
    if !ro.iter().chain(&rt).all(|(g, _)| listed(*g)) {
        return None;
    }
    // One-word items already in base, also the last one (no separator after it).
    let listed_names: HashSet<&str> = (0..bw.len())
        .filter(|&i| item(bw[i]).is_some() || (i > 0 && item(bw[i - 1]).is_some()))
        .map(|i| bare(bw[i]))
        .collect();
    let in_base = |group: &[&str]| matches!(group, [w] if listed_names.contains(bare(w)));
    // Word slices compare by full item text because splitting is deterministic.
    let mut new_ours = HashSet::new();
    for (_, run) in &ro {
        for group in groups(run)? {
            if !multi && group.len() != 1 {
                return None;
            }
            // The same item twice: which copy the other side means is unknown.
            if in_base(group) || !new_ours.insert(group) {
                return None;
            }
        }
    }
    let mut new_theirs = HashSet::new();
    for (g, ws) in &rt {
        let same = ro.iter().any(|(go, wo)| go == g && wo == ws);
        for group in groups(ws)? {
            if (!multi && group.len() != 1) || (!same && new_ours.contains(group)) {
                return None;
            }
            if in_base(group) || !new_theirs.insert(group) {
                return None;
            }
        }
    }
    let mut out = String::with_capacity(o.len() + t.len());
    let (mut ro, mut rt) = (ro.iter().peekable(), rt.iter().peekable());
    for (g, w) in bw.iter().enumerate() {
        let x = ro.next_if(|r| r.0 == g).map(|r| r.1.as_slice());
        let y = rt.next_if(|r| r.0 == g).map(|r| r.1.as_slice());
        match (x, y) {
            (Some(x), Some(y)) if x == y => x.iter().for_each(|w| out.push_str(w)),
            (Some(x), Some(y)) if multi => {
                let (prev, next) = neighbours(&bw, g)?;
                let joined = |run: &[&str]| -> Option<Vec<String>> {
                    Some(
                        groups(run)?
                            .into_iter()
                            .map(|group| group.concat())
                            .collect(),
                    )
                };
                let (x, y) = (joined(x)?, joined(y)?);
                for name in sorted_union(&prev, &next, &x, &y)? {
                    out.push_str(name);
                }
            }
            (Some(x), Some(y)) => {
                let prev = bw.get(g.checked_sub(1)?)?;
                item(prev)?;
                item(w)?;
                // `prev` must be a whole item, not the end of a longer one or
                // of the prose before the list.
                let starts = match g.checked_sub(2).and_then(|i| bw.get(i)) {
                    Some(before) => {
                        item(before).is_some() || prose_end(before) || before.trim().is_empty()
                    }
                    None => true,
                };
                if !starts || bare(prev) != name(prev) {
                    return None;
                }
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

/// Prose punctuation: a word ending in it may belong to text around the list.
fn prose_end(w: &str) -> bool {
    w.trim_end_matches([',', ' ']).ends_with([':', '.'])
}

/// Find complete items on either side of a separator in multi-word mode.
/// Each must be certain to start and end on an item boundary: the left one
/// may not run back through leading text, and neither may run through words
/// that end prose (`:` or `.`).
fn neighbours(bw: &[&str], g: usize) -> Option<(String, String)> {
    let mut start = g.checked_sub(1)?;
    item(bw.get(start)?)?;
    loop {
        let before = start.checked_sub(1)?;
        let w = bw.get(before)?;
        if item(w).is_some() {
            break;
        }
        inner(w)?;
        if prose_end(w) {
            return None;
        }
        start = before;
    }
    let mut end = g;
    while inner(bw.get(end)?).is_some() {
        if prose_end(bw.get(end)?) {
            return None;
        }
        end += 1;
    }
    item(bw.get(end)?)?;
    Some((bw.get(start..g)?.concat(), bw.get(g..=end)?.concat()))
}

/// Insertions are already validated. Compare names without the separator.
fn name(w: &str) -> &str {
    w.strip_suffix(", ").unwrap_or(w)
}

/// Both sides' items inserted between base words `prev` and `next`, in
/// sorted order, when the list is sorted there: `prev` and `next` are items,
/// each side's run is ascending, and the union fits strictly between them.
fn sorted_union<'a, S: AsRef<str>>(
    prev: &str,
    next: &str,
    x: &'a [S],
    y: &'a [S],
) -> Option<Vec<&'a str>> {
    let (lo, hi) = (prev.strip_suffix(", ")?, next.strip_suffix(", ")?);
    let ascending = |ws: &[&str]| ws.windows(2).all(|p| name(p[0]) < name(p[1]));
    let mut all: Vec<&str> = x.iter().chain(y).map(AsRef::as_ref).collect();
    let (left, right) = all.split_at(x.len());
    if !ascending(left) || !ascending(right) {
        return None;
    }
    all.sort_unstable_by_key(|w| name(w));
    let first = name(all.first()?);
    let last = name(all.last()?);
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

    /// Shrunk from `tests/property_string_list.rs`, in both directions.
    #[test]
    fn refuses_repeated_items_and_unknown_starts() {
        for (name, b, o, t) in [
            (
                "one side inserted an item twice",
                "a, c, e, g",
                "a, x, c, x, e, g",
                "a, x, c, e, g",
            ),
            (
                "twice in one run",
                "a, c, e, g",
                "a, x, x, c, e, g",
                "a, c, y, e, g",
            ),
            (
                "a copy of the last item",
                "a, b, c",
                "a, c, b, c",
                "a, b, x, c",
            ),
            (
                "a copy of the last item before `.`",
                "a, b, c. See the docs.",
                "a, c, b, c. See the docs.",
                "a, b, x, c. See the docs.",
            ),
            (
                "a copy of the last item before `)`",
                "levels (a, b, c)",
                "levels (a, c, b, c)",
                "levels (a, b, x, c)",
            ),
            (
                "a copy of the first item after `(`",
                "levels (c, d, e)",
                "levels (c, c, d, e)",
                "levels (c, d, x, e)",
            ),
            (
                "a copy of the first item after `=`",
                "mode=c, d, e",
                "mode=c, c, d, e",
                "mode=c, d, x, e",
            ),
            (
                "order after a two-word first item",
                "Options: r9 b8, f9, w9",
                "Options: r9 b8, c1, f9, w9",
                "Options: r9 b8, d1, f9, w9",
            ),
            (
                "order after a first item glued to `(`",
                "levels (z, b, d)",
                "levels (z, a1, b, d)",
                "levels (z, a2, b, d)",
            ),
        ] {
            let [b, o, t] = [b, o, t].map(|s| format!("\tf(\"{s}\", 1)\n"));
            assert_eq!(go(&b, &o, &t), None, "{name}");
            assert_eq!(go(&b, &t, &o), None, "{name}, swapped");
        }
    }

    #[test]
    fn merges_multi_word_items() {
        let base = "a b, c d, e f, g h";
        for (b, o, t, want) in [
            (
                base,
                "a b, x y, c d, e f, g h",
                "a b, c d, p q, e f, g h",
                "a b, x y, c d, p q, e f, g h",
            ),
            (
                "a, alpha one, kappa four, zeta six",
                "a, alpha one, beta two, kappa four, zeta six",
                "a, alpha one, gamma three, kappa four, zeta six",
                "a, alpha one, beta two, gamma three, kappa four, zeta six",
            ),
            (
                base,
                "a b, c d, dog, e f, g h",
                "a b, c d, dog house, e f, g h",
                "a b, c d, dog, dog house, e f, g h",
            ),
            (
                base,
                "a b, x y, c d, e f, g h",
                "a b, x y, c d, p q, e f, g h",
                "a b, x y, c d, p q, e f, g h",
            ),
            (
                base,
                "a b, native foo, c d, e f, g h",
                "a b, c d, native bar, e f, g h",
                "a b, native foo, c d, native bar, e f, g h",
            ),
        ] {
            let (b, o, t) = (help(b), help(o), help(t));
            assert!(
                !crate::line::merge_lines(&b, &o, &t, &crate::line::Labels::default()).is_clean()
            );
            assert_eq!(go(&b, &o, &t), Some(help(want)));
        }
    }

    #[test]
    fn refuses_ambiguous_multi_word_items() {
        let b = help("alpha one, delta four, zeta six");
        let after_first = "alpha one, beta two, delta four, zeta six";
        let after_second = "alpha one, delta four, omega five, zeta six";
        for (o, t) in [
            ("alpha one, delta x, four, zeta six", after_second),
            ("x, alpha one, delta four, zeta six", after_second),
            (
                after_first,
                "alpha one, charlie three, delta four, zeta six",
            ),
            (after_second, "alpha one, delta four, theta seven, zeta six"),
            (after_first, "alpha one, delta four, beta two, zeta six"),
            (
                after_first,
                "alpha one, beta two, charlie three, delta four, zeta six",
            ),
        ] {
            assert_eq!(go(&b, &help(o), &help(t)), None, "{o} vs {t}");
        }
        for bad in [
            "{x} y, ",
            "%d y, ",
            "\\\" y, ",
            "$ y, ",
            "x  y, ",
            "alpha y, ",
            "new ",
        ] {
            let o = help(&format!("alpha one, {bad}delta four, zeta six"));
            assert_eq!(go(&b, &o, &help(after_second)), None, "{bad}");
        }
        for (b, o, t) in [
            (
                "Comma separated, Options: zz top, zzz end, q r",
                "Comma separated, Options: zz top, b c, zzz end, q r",
                "Comma separated, Options: zz top, d e, zzz end, q r",
            ),
            (
                "x, aa bb, cc dd, g h. See the docs, ee ff",
                "x, aa bb, cc dd, g0 h0, g h. See the docs, ee ff",
                "x, aa bb, cc dd, g1 h1, g h. See the docs, ee ff",
            ),
        ] {
            assert_eq!(go(&help(b), &help(o), &help(t)), None, "{b}");
        }
        assert_eq!(
            go(
                &help("a, b c, f g, z"),
                &help("a, b c, e x, d y, f g, z"),
                &help("a, b c, e q, f g, z")
            ),
            None
        );
    }
}
