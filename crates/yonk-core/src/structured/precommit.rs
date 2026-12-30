//! `.pre-commit-config.yaml`: the `repos:` list merged block by block, keyed
//! by each entry's `repo:` URL.
//!
//! `pre-commit autoupdate` run on two branches bumps the same `rev:` line to
//! two different tags, which the line merge leaves as a conflict. Here the
//! `repos:` list is split, by lines (no YAML library), into one block per
//! `- repo: <url>` item, and the blocks are merged 3-way by URL:
//!
//! - a block changed on one side only takes that side;
//! - a block whose only change on both sides is its `rev:` line takes the
//!   higher tag ([`bump::pick_higher`] with [`Scheme::Tag`]), or conflicts
//!   when the rule can't tell (a downgrade, a commit hash, `v1` vs `1.2`);
//!   a commit pin written by `pre-commit autoupdate --freeze`
//!   (`rev: <sha>  # frozen: v1.2.3`) on both sides is compared by its
//!   frozen tag, and the winning side's line (sha and comment) is kept
//!   whole; a pin without that comment on either side is a bare hash, so a
//!   conflict;
//! - a block whose `rev:` was bumped on both sides, and that also changed
//!   elsewhere (hooks, args), takes the higher tag on every side and then
//!   merges by lines inside the block; if that line merge conflicts, or the
//!   rule can't pick a tag, the whole file goes to the line merge;
//! - a block added on one side is kept, in our layout, after the block it
//!   followed on its side; one removed on one side and unchanged on the
//!   other is removed; removed on one side and changed on the other is a
//!   conflict.
//!
//! The text before the list (`ci:`, `default_language_version:`, ...) and
//! after it (top-level keys that follow) must be changed on at most one side.
//!
//! Anything else is [`Structured::Unsupported`], so the caller runs the
//! ordinary line merge: a file without a single block-style `repos:` key
//! (flow style, `repos: [...]`), anchors, aliases or tags, tab indentation,
//! several documents, a repeated URL (several `repo: local` entries), a
//! missing final newline, reordered blocks, a repo replaced on one side (a
//! changed URL counts as this) next to one the other side added, removed or
//! replaced, the same block changed on both
//! sides in any other way (hooks, args) without a `rev:` bump on both, a
//! block added on both sides with different content, or added blocks whose
//! order can't be the one both sides have (hooks run in list order).

use std::borrow::Cow;

use super::bump::{self, Scheme, Side};
use super::Structured;
use crate::line;

/// One `- repo:` item: its URL and its lines (with their line endings),
/// from the item line up to the next item or the text after the list.
#[derive(Debug, Clone, Copy)]
struct Block<'a> {
    url: &'a str,
    text: &'a str,
}

/// A parsed file: text before the first item, the items, text after.
#[derive(Debug)]
struct Config<'a> {
    head: &'a str,
    blocks: Vec<Block<'a>>,
    tail: &'a str,
}

/// Merge three versions of a `.pre-commit-config.yaml`.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    merge_parsed(&b, &o, &t)
}

fn merge_parsed<'a>(b: &Config<'a>, o: &Config<'a>, t: &Config<'a>) -> Structured {
    let (Some(head), Some(tail)) = (
        take_one_side(b.head, o.head, t.head),
        take_one_side(b.tail, o.tail, t.tail),
    ) else {
        return Structured::Unsupported;
    };

    // Blocks present in all three keep the same relative order everywhere:
    // a reorder is left to the line merge.
    let common = |c: &Config<'a>| -> Vec<&'a str> {
        c.blocks
            .iter()
            .map(|x| x.url)
            .filter(|u| [b, o, t].iter().all(|c| find(c, u).is_some()))
            .collect()
    };
    let order = common(b);
    if common(o) != order || common(t) != order {
        return Structured::Unsupported;
    }

    // Our layout first: (url, text, added by us).
    let mut out: Vec<(&str, Cow<'a, str>, bool)> =
        Vec::with_capacity(o.blocks.len() + t.blocks.len());
    for ob in &o.blocks {
        match (find(b, ob.url), find(t, ob.url)) {
            (Some(bb), Some(tb)) => match merge_block(ob.url, bb.text, ob.text, tb.text) {
                Ok(text) => out.push((ob.url, text, false)),
                Err(Structured::Conflict(None)) => return Structured::conflict_on(ob.url),
                Err(s) => return s,
            },
            // Removed by them: fine only if we left it alone.
            (Some(bb), None) => {
                if bb.text != ob.text {
                    return Structured::conflict_on(ob.url);
                }
            }
            (None, Some(tb)) => {
                if tb.text != ob.text {
                    return Structured::Unsupported;
                }
                out.push((ob.url, Cow::Borrowed(ob.text), true));
            }
            (None, None) => out.push((ob.url, Cow::Borrowed(ob.text), true)),
        }
    }
    // Removed by us: fine only if they left it alone.
    for bb in &b.blocks {
        if find(o, bb.url).is_none() {
            if let Some(tb) = find(t, bb.url) {
                if tb.text != bb.text {
                    return Structured::conflict_on(bb.url);
                }
            }
        }
    }
    if replaced_beside_change(&order, b, o, t) {
        return Structured::Unsupported;
    }
    // Their additions go after the block they followed on their side (and
    // after any blocks we added there), or first.
    let mut prev: Option<&str> = None;
    for tb in &t.blocks {
        let in_base = find(b, tb.url).is_some();
        let in_ours = find(o, tb.url).is_some();
        if in_base || in_ours {
            if out.iter().any(|x| x.0 == tb.url) {
                prev = Some(tb.url);
            }
            continue;
        }
        let mut at = match prev {
            Some(p) => out.iter().position(|x| x.0 == p).map_or(0, |i| i + 1),
            None => 0,
        };
        while at < out.len() && out[at].2 {
            at += 1;
        }
        out.insert(at, (tb.url, Cow::Borrowed(tb.text), false));
        prev = Some(tb.url);
    }
    // `out` has our order. When theirs differs (repos both sides added, or
    // one of theirs put before one of those), no order is right for both.
    let their_order: Vec<usize> = out
        .iter()
        .filter_map(|x| t.blocks.iter().position(|tb| tb.url == x.0))
        .collect();
    if their_order.windows(2).any(|w| w[0] > w[1]) {
        return Structured::Unsupported;
    }

    let len = head.len() + tail.len() + out.iter().map(|x| x.1.len()).sum::<usize>();
    let mut text = String::with_capacity(len);
    text.push_str(head);
    for (_, block, _) in &out {
        text.push_str(block);
    }
    text.push_str(tail);
    // The result must read back as the same kind of file.
    if parse(&text).is_none() {
        return Structured::Unsupported;
    }
    Structured::Clean(text)
}

/// Whether, between two neighbouring blocks of `common` (the URLs all three
/// versions have), one side replaced a repo and the other side changed the
/// list of repos too. A changed URL reads as one block removed and one added,
/// so nothing says which base block an added one stands for, and the order of
/// the two sides' blocks would be a guess: hooks run in list order.
fn replaced_beside_change<'a>(
    common: &[&str],
    b: &Config<'a>,
    o: &Config<'a>,
    t: &Config<'a>,
) -> bool {
    let gaps = |c: &Config<'a>| -> Vec<Vec<&'a str>> {
        c.blocks
            .split(|x| common.contains(&x.url))
            .map(|gap| gap.iter().map(|x| x.url).collect())
            .collect()
    };
    let (b, o, t) = (gaps(b), gaps(o), gaps(t));
    b.iter().zip(&o).zip(&t).any(|((b, o), t)| {
        let replaced =
            |s: &[&str]| s.iter().any(|u| !b.contains(u)) && b.iter().any(|u| !s.contains(u));
        o != b && t != b && o != t && (replaced(o) || replaced(t))
    })
}

/// The block for `url`.
fn find<'a>(c: &Config<'a>, url: &str) -> Option<Block<'a>> {
    c.blocks.iter().find(|x| x.url == url).copied()
}

/// The side that changed `base`, or either when both made the same change;
/// `None` when they changed it differently.
fn take_one_side<'a>(base: &str, ours: &'a str, theirs: &'a str) -> Option<&'a str> {
    if ours == theirs || theirs == base {
        Some(ours)
    } else if ours == base {
        Some(theirs)
    } else {
        None
    }
}

/// Merge one block present in all three versions.
fn merge_block<'a>(
    url: &str,
    base: &str,
    ours: &'a str,
    theirs: &'a str,
) -> Result<Cow<'a, str>, Structured> {
    if let Some(text) = take_one_side(base, ours, theirs) {
        return Ok(Cow::Borrowed(text));
    }
    let Some((b, o, t)) = rev_only_change(base, ours, theirs) else {
        return bumped_and_changed(url, base, ours, theirs)
            .map(Cow::Owned)
            .ok_or(Structured::Unsupported);
    };
    let (b, o, t) = compared_tags(b, o, t);
    let side = bump::pick_higher(b, o, t, Scheme::Tag).ok_or(Structured::unnamed_conflict())?;
    bump::record(url, o, t, side);
    Ok(Cow::Borrowed(match side {
        Side::Ours => ours,
        Side::Theirs => theirs,
    }))
}

/// The three tags to compare: the frozen tags when both sides are
/// `--freeze` commit pins (the base may be frozen too, or still a plain
/// tag, on the first `--freeze`), otherwise the `rev:` values themselves.
fn compared_tags<'a>(b: Rev<'a>, o: Rev<'a>, t: Rev<'a>) -> (&'a str, &'a str, &'a str) {
    match (o.frozen, t.frozen) {
        (Some(of), Some(tf)) if is_commit(o.value) && is_commit(t.value) => {
            (b.frozen.unwrap_or(b.value), of, tf)
        }
        _ => (b.value, o.value, t.value),
    }
}

/// A block whose `rev:` was bumped on both sides and that also changed in
/// other lines: the higher tag's `rev:` line replaces the `rev:` line of
/// the base and of the other side, then the three blocks are merged by
/// lines. `None` (so the whole file goes to the line merge) unless both
/// sides bumped, the rule picks a side, and the line merge is clean.
fn bumped_and_changed(url: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (bs, bl, br) = rev_line(base)?;
    let (os, ol, or) = rev_line(ours)?;
    let (ts, tl, tr) = rev_line(theirs)?;
    if or.value == br.value || tr.value == br.value {
        return None;
    }
    let (bv, ov, tv) = compared_tags(br, or, tr);
    let side = bump::pick_higher(bv, ov, tv, Scheme::Tag)?;
    let swap = |text: &str, at: usize, old: &str, new: &str| {
        let mut s = String::with_capacity(text.len() + new.len());
        s.push_str(&text[..at]);
        s.push_str(new);
        s.push_str(&text[at + old.len()..]);
        s
    };
    let (b, o, t) = match side {
        Side::Ours => (
            swap(base, bs, bl, ol),
            Cow::Borrowed(ours),
            Cow::Owned(swap(theirs, ts, tl, ol)),
        ),
        Side::Theirs => (
            swap(base, bs, bl, tl),
            Cow::Owned(swap(ours, os, ol, tl)),
            Cow::Borrowed(theirs),
        ),
    };
    let lm = line::merge_lines(&b, &o, &t, &line::Labels::default());
    if !lm.is_clean() {
        return None;
    }
    bump::record(url, ov, tv, side);
    Some(lm.text)
}

/// The item's single `rev:` line in a block (at the item's key column):
/// its byte offset, the line with its ending, and its value. `None` when
/// there is no such line, more than one, or one this merge can't read.
fn rev_line(block: &str) -> Option<(usize, &str, Rev<'_>)> {
    let mut it = lines(block);
    let item = it.next()?;
    let key_col = item_key_col(item)?;
    let mut at = item.len();
    let mut found = None;
    for l in it {
        if indent(l) == key_col && l[key_col..].starts_with("rev:") {
            if found.is_some() {
                return None;
            }
            found = Some((at, l, rev_value(l, key_col)?));
        }
        at += l.len();
    }
    found
}

/// A `rev:` value and, for a `--freeze` pin, the tag in its
/// `# frozen: <tag>` comment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Rev<'a> {
    value: &'a str,
    frozen: Option<&'a str>,
}

/// Whether a `rev:` value looks like a commit hash, as `--freeze` writes
/// (a full or abbreviated hex sha).
fn is_commit(value: &str) -> bool {
    (7..=64).contains(&value.len()) && value.bytes().all(|c| c.is_ascii_hexdigit())
}

/// When the three blocks differ in exactly one line, the same line on both
/// sides, and that line is the item's `rev:` in all three: the three values.
fn rev_only_change<'a>(
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
) -> Option<(Rev<'a>, Rev<'a>, Rev<'a>)> {
    let (mut b, mut o, mut t) = (lines(base), lines(ours), lines(theirs));
    let item = b.next()?;
    if o.next()? != item || t.next()? != item {
        return None;
    }
    let key_col = item_key_col(item)?;
    let mut found = None;
    loop {
        match (b.next(), o.next(), t.next()) {
            (None, None, None) => return found,
            (Some(bl), Some(ol), Some(tl)) => {
                if bl == ol && bl == tl {
                    continue;
                }
                if found.is_some() || bl == ol || bl == tl {
                    return None;
                }
                found = Some((
                    rev_value(bl, key_col)?,
                    rev_value(ol, key_col)?,
                    rev_value(tl, key_col)?,
                ));
            }
            _ => return None,
        }
    }
}

/// The value of a `rev:` key at column `key_col`, without quotes, and the
/// tag of a trailing `# frozen: <tag>` comment. Any other comment is
/// allowed and ignored; a frozen comment with more than one word after
/// `frozen:` counts as no frozen tag.
fn rev_value(line: &str, key_col: usize) -> Option<Rev<'_>> {
    let line = line.trim_end_matches(['\n', '\r']);
    let rest = line.get(key_col..)?;
    if !line[..key_col].bytes().all(|c| c == b' ') {
        return None;
    }
    let value = rest.strip_prefix("rev:")?;
    if !value.starts_with(' ') {
        return None;
    }
    let value = value.trim();
    let (value, after) = match value.as_bytes().first()? {
        q @ (b'"' | b'\'') => {
            let close = value[1..].find(*q as char)? + 1;
            (&value[1..close], value[close + 1..].trim_start())
        }
        _ => match value.find(char::is_whitespace) {
            Some(i) => (&value[..i], value[i..].trim_start()),
            None => (value, ""),
        },
    };
    if !(after.is_empty() || after.starts_with('#')) || value.is_empty() {
        return None;
    }
    let frozen = after
        .strip_prefix('#')
        .and_then(|c| c.trim_start().strip_prefix("frozen:"))
        .map(str::trim)
        .filter(|tag| !tag.is_empty() && !tag.contains(char::is_whitespace));
    Some(Rev { value, frozen })
}

/// Lines with their endings.
fn lines(s: &str) -> std::str::SplitInclusive<'_, char> {
    s.split_inclusive('\n')
}

/// Count of leading spaces.
fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// Blank, or a comment.
fn is_trivia(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

/// For an item line `<indent>-<spaces>repo: <url>`: the column of `repo`.
fn item_key_col(line: &str) -> Option<usize> {
    let ind = indent(line);
    let after_dash = line[ind..].strip_prefix('-')?;
    let spaces = after_dash.len() - after_dash.trim_start_matches(' ').len();
    if spaces == 0 || !after_dash[spaces..].starts_with("repo:") {
        return None;
    }
    Some(ind + 1 + spaces)
}

/// The URL of an item line, unquoted; `None` for anything else.
fn item_url(line: &str) -> Option<&str> {
    let col = item_key_col(line)?;
    let value = line[col..].strip_prefix("repo:")?;
    if !value.starts_with([' ', '\r', '\n']) {
        return None;
    }
    let value = value.trim();
    let value = match value.as_bytes().first()? {
        q @ (b'"' | b'\'') => {
            let inner = &value[1..];
            let close = inner.find(*q as char)?;
            let after = inner[close + 1..].trim_start();
            if !(after.is_empty() || after.starts_with('#')) {
                return None;
            }
            &inner[..close]
        }
        _ => match value.find(" #") {
            Some(i) => value[..i].trim_end(),
            None => value,
        },
    };
    (!value.is_empty() && !value.contains(char::is_whitespace)).then_some(value)
}

/// YAML that a line split can't follow: anchors, aliases, tags, merge keys,
/// complex keys, document markers (other than a leading `---`).
fn has_unsafe_yaml(line: &str, first: bool) -> bool {
    let t = line.trim_end_matches(['\n', '\r']);
    if t.trim_start_matches(' ').starts_with('\t') {
        return true;
    }
    if t.starts_with("...") || (t.starts_with("---") && !(first && t.trim_end() == "---")) {
        return true;
    }
    let body = t.trim_start();
    if body.starts_with('#') {
        return false;
    }
    if body.starts_with("? ") || body == "?" || body.contains("<<:") {
        return true;
    }
    // A value or item that starts with `&`, `*` or `!`.
    let mut rest = body;
    loop {
        let r = rest.trim_start();
        let r = r.strip_prefix("- ").unwrap_or(r);
        if r.starts_with(['&', '*', '!']) {
            return true;
        }
        let Some(i) = r.find(": ") else {
            return false;
        };
        rest = &r[i + 2..];
        if rest.trim_start().starts_with('#') {
            return false;
        }
    }
}

/// Split a file into the text before its `repos:` items, the items, and the
/// text after; `None` for any shape this merge doesn't handle.
fn parse(text: &str) -> Option<Config<'_>> {
    if !text.ends_with('\n') {
        return None;
    }
    let mut offset = 0;
    let mut repos_end = None;
    for (i, line) in lines(text).enumerate() {
        if has_unsafe_yaml(line, i == 0) {
            return None;
        }
        let bare = line.trim_end();
        if let Some(after) = bare.strip_prefix("repos:") {
            let after = after.trim_start();
            if repos_end.is_some() || !(after.is_empty() || after.starts_with('#')) {
                return None;
            }
            repos_end = Some(offset + line.len());
        }
        offset += line.len();
    }
    let repos_end = repos_end?;

    // Trivia after `repos:` stays in the head.
    let mut pos = repos_end;
    let mut items = lines(&text[repos_end..]).peekable();
    while let Some(line) = items.peek() {
        if !is_trivia(line) {
            break;
        }
        pos += line.len();
        items.next();
    }
    let head = &text[..pos];
    let first = items.peek()?;
    let list_indent = indent(first);
    item_key_col(first)?;

    let mut blocks: Vec<Block<'_>> = Vec::new();
    let mut start = pos;
    let mut url: Option<&str> = None;
    let mut tail_at = text.len();
    for line in items {
        let ind = indent(line);
        if is_trivia(line) || ind > list_indent {
            pos += line.len();
            continue;
        }
        if ind == list_indent && line[ind..].starts_with('-') {
            let u = item_url(line)?;
            if let Some(prev) = url {
                blocks.push(Block {
                    url: prev,
                    text: &text[start..pos],
                });
            }
            if blocks.iter().any(|b| b.url == u) || url == Some(u) {
                return None;
            }
            url = Some(u);
            start = pos;
            pos += line.len();
            continue;
        }
        // A top-level key after the list ends it.
        if ind == 0 && !line.starts_with('-') {
            tail_at = pos;
            break;
        }
        return None;
    }
    blocks.push(Block {
        url: url?,
        text: &text[start..tail_at],
    });
    let tail = &text[tail_at..];
    if tail.lines().any(|l| l.trim_start().starts_with("- repo:")) {
        return None;
    }
    Some(Config { head, blocks, tail })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line;
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
    use std::path::Path;

    const PATH: &str = ".pre-commit-config.yaml";

    /// `tests/fixtures/bumps/precommit/<case>/<file>`.
    fn fixture_file(case: &str, file: &str) -> String {
        let dir = crate::test_support::manifest_dir().join("../../tests/fixtures/bumps/precommit");
        std::fs::read_to_string(dir.join(case).join(file)).unwrap()
    }

    fn fixture(case: &str) -> [String; 3] {
        ["base", "ours", "theirs"].map(|f| fixture_file(case, f))
    }

    fn driver(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
        merge_files_report(
            Path::new(PATH),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .unwrap()
        .outcome
    }

    fn git(base: &str, ours: &str, theirs: &str) -> line::LineMerge {
        line::merge_lines(base, ours, theirs, &line::Labels::default())
    }

    /// flask 4e6384da325f: `pre-commit autoupdate` on 3.0.x and main bumped
    /// ruff to v0.5.6 and v0.6.2; the merge kept v0.6.2.
    #[test]
    fn precommit_both_autoupdate() {
        let [b, o, t] = fixture("both_autoupdate");
        assert!(!git(&b, &o, &t).is_clean());
        let want = fixture_file("both_autoupdate", "expected");
        assert!(want.contains("rev: v0.6.2"));
        assert_eq!(driver(&b, &o, &t), MergeOutcome::Clean(want.clone()));
        // Either side may hold the higher tag.
        assert_eq!(driver(&b, &t, &o), MergeOutcome::Clean(want));
    }

    /// Both sides bumped ruff; the side with the lower tag also added
    /// hook args. The higher tag wins and the args are kept.
    #[test]
    fn precommit_bump_and_hooks() {
        let [b, o, t] = fixture("bump_and_hooks");
        assert!(!git(&b, &o, &t).is_clean());
        let want = fixture_file("bump_and_hooks", "expected");
        assert!(want.contains("rev: v0.6.2") && want.contains("args: [--fix]"));
        assert_eq!(driver(&b, &o, &t), MergeOutcome::Clean(want.clone()));
        assert_eq!(driver(&b, &t, &o), MergeOutcome::Clean(want));
    }

    #[test]
    fn rev_bumped_both_sides_with_other_changes() {
        const RUFF: &str = "      - id: ruff\n";
        let bump = |s: &str, v: &str| edit(s, "rev: v0.3.5", &format!("rev: {v}"));
        let args = |s: &str, a: &str| edit(s, RUFF, &format!("{RUFF}        args: [{a}]\n"));
        let fmt = |s: &str| edit(s, RUFF, &format!("{RUFF}      - id: ruff-format\n"));
        // (ours, theirs, expected) where expected None means Unsupported
        // (the whole file goes to the line merge).
        let cases: Vec<(&str, String, String, Option<String>)> = vec![
            (
                "lower side added args",
                args(&bump(BASE, "v0.4.0"), "--fix"),
                bump(BASE, "v0.5.0"),
                Some(args(&bump(BASE, "v0.5.0"), "--fix")),
            ),
            (
                "higher side added args",
                args(&bump(BASE, "v0.5.0"), "--fix"),
                bump(BASE, "v0.4.0"),
                Some(args(&bump(BASE, "v0.5.0"), "--fix")),
            ),
            (
                "each side changed different hooks",
                args(&bump(BASE, "v0.4.0"), "--fix"),
                edit(
                    &bump(BASE, "v0.5.0"),
                    "      - id: ruff\n",
                    "      - id: ruff\n        verbose: true\n",
                ),
                None,
            ),
            (
                "higher side's rev line carries a comment",
                bump(&fmt(BASE), "v0.4.0"),
                bump(BASE, "v0.5.0  # latest"),
                Some(fmt(&bump(BASE, "v0.5.0  # latest"))),
            ),
            (
                "conflicting hook args",
                args(&bump(BASE, "v0.4.0"), "--fix"),
                args(&bump(BASE, "v0.5.0"), "--unsafe-fixes"),
                None,
            ),
            (
                "downgrade",
                args(&bump(BASE, "v0.2.0"), "--fix"),
                bump(BASE, "v0.5.0"),
                None,
            ),
            (
                "commit hash",
                args(&bump(BASE, "0123456789abcdef"), "--fix"),
                bump(BASE, "v0.5.0"),
                None,
            ),
            (
                "same tag on both sides",
                args(&bump(BASE, "v0.5.0"), "--fix"),
                bump(BASE, "v0.5.0"),
                None,
            ),
            (
                "only one side bumped",
                args(BASE, "--fix"),
                bump(BASE, "v0.5.0"),
                None,
            ),
            (
                "two rev lines",
                args(&bump(BASE, "v0.4.0"), "--fix")
                    .replace("rev: v0.4.0\n", "rev: v0.4.0\n    rev: v0.4.1\n"),
                bump(BASE, "v0.5.0"),
                None,
            ),
        ];
        for (what, o, t, want) in cases {
            let got = merge(BASE, &o, &t);
            match want {
                Some(w) => {
                    assert_eq!(got, Structured::Clean(w.clone()), "{what}");
                    // Same answer with the sides swapped.
                    assert_eq!(merge(BASE, &t, &o), Structured::Clean(w), "{what} swapped");
                }
                None => {
                    assert_eq!(got, Structured::Unsupported, "{what}");
                    // Through the driver: never a clean merge the line merge
                    // wouldn't give.
                    let lm = git(BASE, &o, &t);
                    let out = driver(BASE, &o, &t);
                    assert_eq!(out.text(), lm.text, "{what}");
                }
            }
        }
    }

    #[test]
    fn precommit_hook_args_changed_both_sides_conflicts() {
        let [b, o, t] = fixture("hook_args_both_sides");
        assert_eq!(merge(&b, &o, &t), Structured::Unsupported);
        let out = driver(&b, &o, &t);
        assert!(out.conflicts() > 0, "{out:?}");
        assert!(out.text().contains("<<<<<<< ours\n"));
        assert_eq!(out.text(), git(&b, &o, &t).text);
    }

    #[test]
    fn precommit_unrecognised_shape_falls_back() {
        let [b, o, t] = fixture("flow_style");
        assert_eq!(merge(&b, &o, &t), Structured::Unsupported);
        let lm = git(&b, &o, &t);
        assert!(!lm.is_clean());
        let r = merge_files_report(Path::new(PATH), &b, &o, &t, &MergeOptions::default()).unwrap();
        assert_eq!(r.outcome.text(), lm.text);
        assert_eq!(r.outcome.conflicts(), lm.conflicts);
    }

    const BASE: &str = "\
ci:
  autoupdate_schedule: monthly
repos:
  - repo: https://github.com/astral-sh/ruff-pre-commit
    rev: v0.3.5
    hooks:
      - id: ruff
  - repo: https://github.com/pre-commit/pre-commit-hooks
    rev: v4.6.0
    hooks:
      - id: check-merge-conflict
";

    fn edit(s: &str, from: &str, to: &str) -> String {
        assert!(s.contains(from), "{from}");
        s.replacen(from, to, 1)
    }

    #[test]
    fn rev_bumps_and_one_sided_changes() {
        let ruff = |v: &str| edit(BASE, "rev: v0.3.5", &format!("rev: {v}"));
        let hooks = |v: &str| edit(BASE, "rev: v4.6.0", &format!("rev: {v}"));
        // (ours, theirs, expected) where expected None is a conflict.
        let cases: Vec<(String, String, Option<String>)> = vec![
            (ruff("v0.4.0"), ruff("v0.5.0"), Some(ruff("v0.5.0"))),
            (ruff("v0.5.0"), ruff("v0.4.0"), Some(ruff("v0.5.0"))),
            // Each side bumped a different repo: the line merge's job too.
            (
                ruff("v0.4.0"),
                hooks("v5.0.0"),
                Some(edit(&ruff("v0.4.0"), "rev: v4.6.0", "rev: v5.0.0")),
            ),
            // A downgrade, a commit hash, a mixed `v` prefix: conflict.
            (ruff("v0.2.0"), ruff("v0.4.0"), None),
            (ruff("0123456789abcdef"), ruff("v0.4.0"), None),
            (ruff("0.4.0"), ruff("v0.5.0"), None),
            // Quoted tags compare by value.
            (ruff("'v0.4.0'"), ruff("'v0.5.0'"), Some(ruff("'v0.5.0'"))),
        ];
        for (o, t, want) in cases {
            let got = merge(BASE, &o, &t);
            match want {
                Some(w) => assert_eq!(got, Structured::Clean(w), "{o}\n{t}"),
                None => assert!(got.is_conflict(), "{o}\n{t}"),
            }
        }
    }

    #[test]
    fn conflicts_are_never_clean_through_the_driver() {
        let o = edit(BASE, "rev: v0.3.5", "rev: v0.2.0");
        let t = edit(BASE, "rev: v0.3.5", "rev: v0.4.0");
        let out = driver(BASE, &o, &t);
        assert!(out.conflicts() > 0, "{out:?}");
    }

    const NEW_A: &str =
        "  - repo: https://example.com/a\n    rev: v1.0.0\n    hooks:\n      - id: a\n";
    const NEW_B: &str =
        "  - repo: https://example.com/b\n    rev: v2.0.0\n    hooks:\n      - id: b\n";

    #[test]
    fn additions_and_removals() {
        let second = "  - repo: https://github.com/pre-commit/pre-commit-hooks\n";
        let at_end = |s: &str| format!("{BASE}{s}");
        let at_mid = |s: &str| edit(BASE, second, &format!("{s}{second}"));
        // Both added different repos at the end: ours first.
        assert_eq!(
            merge(BASE, &at_end(NEW_A), &at_end(NEW_B)),
            Structured::Clean(format!("{BASE}{NEW_A}{NEW_B}"))
        );
        // Theirs added in the middle, ours at the end; theirs also bumped.
        let t = edit(&at_mid(NEW_B), "rev: v0.3.5", "rev: v0.4.0");
        let want = edit(&at_mid(NEW_B), "rev: v0.3.5", "rev: v0.4.0") + NEW_A;
        assert_eq!(merge(BASE, &at_end(NEW_A), &t), Structured::Clean(want));
        // Same repo added on both sides, same text: once; different: line merge.
        assert_eq!(
            merge(BASE, &at_end(NEW_A), &at_end(NEW_A)),
            Structured::Clean(at_end(NEW_A))
        );
        let a2 = NEW_A.replace("v1.0.0", "v1.1.0");
        assert_eq!(
            merge(BASE, &at_end(NEW_A), &at_end(&a2)),
            Structured::Unsupported
        );
        // Removed by us, untouched by them: removed. Bumped by them: conflict.
        let start = BASE.find("  - repo: https://github.com/astral").unwrap();
        let end = BASE.find(second).unwrap();
        let removed = format!("{}{}", &BASE[..start], &BASE[end..]);
        let bumped = edit(BASE, "rev: v0.3.5", "rev: v0.4.0");
        assert_eq!(
            merge(BASE, &removed, &at_end(NEW_B)),
            Structured::Clean(format!("{removed}{NEW_B}"))
        );
        assert!(merge(BASE, &removed, &bumped).is_conflict());
        assert!(merge(BASE, &bumped, &removed).is_conflict());
    }

    /// Both sides added repos a and c, in opposite orders: git's conflict,
    /// not a clean merge in our order.
    #[test]
    fn repos_added_in_different_orders_conflict() {
        let new_c = NEW_A.replace("com/a", "com/c").replace("id: a", "id: c");
        let ours = format!("{BASE}{NEW_A}{new_c}");
        let theirs = format!("{BASE}{new_c}{NEW_B}{NEW_A}");
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let got = driver(BASE, o, t);
            assert!(got.conflicts() > 0, "{got:?}");
            assert_eq!(got.text(), git(BASE, o, t).text);
        }
    }

    /// Every way for each side to add some of three repos, in any order,
    /// around two base repos: a clean merge has the order of both sides, or
    /// is git's text.
    #[test]
    fn added_repos_keep_both_orders() {
        fn grow(seq: &str, all: &mut Vec<String>) {
            all.push(seq.to_owned());
            let last = seq.chars().filter(|c| c.is_ascii_uppercase()).max();
            for c in ('A'..='C').filter(|c| Some(*c) > last) {
                for at in 0..=seq.len() {
                    let mut next = seq.to_owned();
                    next.insert(at, c);
                    grow(&next, all);
                }
            }
        }
        let render = |seq: &str| {
            let blocks = seq.chars().map(|c| {
                format!("  - repo: https://x/{c}\n    rev: v1.0.0\n    hooks:\n      - id: {c}\n")
            });
            format!("repos:\n{}", blocks.collect::<String>())
        };
        let mut all = Vec::new();
        grow("hk", &mut all);
        assert_eq!(all.len(), 106);
        let base = render("hk");
        let (mut clean, mut refused) = (0, 0);
        for x in &all {
            for y in &all {
                let (o, t) = (render(x), render(y));
                let Structured::Clean(text) = merge(&base, &o, &t) else {
                    assert_eq!(
                        driver(&base, &o, &t).text(),
                        git(&base, &o, &t).text,
                        "{x} {y}"
                    );
                    refused += 1;
                    continue;
                };
                let got = parse(&text).unwrap();
                let got: String = got.blocks.iter().map(|b| &b.url[10..]).collect();
                for side in [x, y] {
                    let kept: String = got.chars().filter(|c| side.contains(*c)).collect();
                    assert_eq!(&kept, side, "{x} {y}: {got}");
                }
                clean += 1;
            }
        }
        // Neither outcome is the only one.
        assert!(clean > 1000 && refused > 1000, "{clean} {refused}");
    }

    /// Each side changed another repo's URL: git's clean text, not one with
    /// the first repo moved to the end.
    #[test]
    fn neighbouring_urls_changed() {
        let [b, o, t] = fixture("neighbouring_urls_changed");
        let want = fixture_file("neighbouring_urls_changed", "expected");
        assert_eq!(git(&b, &o, &t).text, want);
        assert_eq!(driver(&b, &o, &t), MergeOutcome::Clean(want.clone()));
        assert_eq!(driver(&b, &t, &o), MergeOutcome::Clean(want));
    }

    /// Every way for each side to keep, rename, remove or add beside each of
    /// four repos: a clean merge has the repos in the one order both sides
    /// allow, or is git's text.
    #[test]
    fn renamed_repos_keep_their_place() {
        const N: usize = 4;
        // Per repo: 0 kept, 1 renamed, 2 removed, 3 kept with a new one after.
        let render = |side: &str, edits: [usize; N]| {
            let mut s = String::from("repos:\n");
            let mut block = |name: &str, hook: usize| {
                s.push_str(&format!(
                    "  - repo: https://x/{name}\n    rev: v1.{hook}.0\n    hooks:\n      - id: h{hook}\n"
                ))
            };
            for (i, e) in edits.into_iter().enumerate() {
                match e {
                    0 => block(&format!("r{i}"), i),
                    1 => block(&format!("r{i}-{side}"), i),
                    2 => {}
                    _ => {
                        block(&format!("r{i}"), i);
                        block(&format!("new{i}-{side}"), i + N);
                    }
                }
            }
            s
        };
        let slots = |text: &str| -> Vec<usize> {
            parse(text)
                .unwrap()
                .blocks
                .iter()
                .map(|x| {
                    let i = x.url.find(|c: char| c.is_ascii_digit()).unwrap();
                    let slot = 2 * x.url[i..i + 1].parse::<usize>().unwrap();
                    slot + usize::from(x.url.contains("new"))
                })
                .collect()
        };
        let all =
            |n: usize| -> [usize; N] { std::array::from_fn(|i| n / 4usize.pow(i as u32) % 4) };
        let base = render("", [0; N]);
        let (mut structured, mut renames) = (0, 0);
        for x in 0..4usize.pow(N as u32) {
            for y in 0..4usize.pow(N as u32) {
                let (ex, ey) = (all(x), all(y));
                let (o, t) = (render("ours", ex), render("theirs", ey));
                let Structured::Clean(text) = merge(&base, &o, &t) else {
                    // The driver's fallback for one rename on each side.
                    let one = |e: [usize; N]| e.iter().sum::<usize>() == 1;
                    if one(ex) && one(ey) {
                        let lm = git(&base, &o, &t);
                        assert_eq!(driver(&base, &o, &t).text(), lm.text, "{ex:?} {ey:?}");
                        assert_eq!(lm.is_clean(), ex != ey, "{ex:?} {ey:?}");
                        renames += 1;
                    }
                    continue;
                };
                let got = slots(&text);
                assert!(got.is_sorted(), "{ex:?} {ey:?}\n{text}");
                structured += 1;
            }
        }
        // Not everything is refused; one rename on each side is, for the same
        // repo or neighbours.
        assert!(structured > 1000, "{structured}");
        assert_eq!(renames, N + 2 * (N - 1));
    }

    #[test]
    fn unsupported_shapes() {
        let bumped = edit(BASE, "rev: v0.3.5", "rev: v0.4.0");
        let other = edit(BASE, "rev: v0.3.5", "rev: v0.5.0");
        let swapped = {
            let i = BASE
                .find("  - repo: https://github.com/pre-commit")
                .unwrap();
            let j = BASE.find("  - repo:").unwrap();
            format!("{}{}{}", &BASE[..j], &BASE[i..], &BASE[j..i])
        };
        let bad: &[(&str, String)] = &[
            ("no final newline", BASE.trim_end().to_string()),
            ("anchor", edit(BASE, "rev: v4.6.0", "rev: &r v4.6.0")),
            ("alias", edit(BASE, "rev: v4.6.0", "rev: *r")),
            ("tag", edit(BASE, "rev: v4.6.0", "rev: !!str v4.6.0")),
            ("two documents", format!("{BASE}---\nrepos:\n")),
            ("tab", edit(BASE, "    rev: v4.6.0", "\trev: v4.6.0")),
            (
                "duplicate url",
                edit(
                    BASE,
                    "pre-commit/pre-commit-hooks",
                    "astral-sh/ruff-pre-commit",
                ),
            ),
            ("reordered", swapped),
            (
                "item not led by repo",
                edit(
                    BASE,
                    "  - repo: https://github.com/pre-commit/pre-commit-hooks\n    rev: v4.6.0\n",
                    "  - rev: v4.6.0\n    repo: https://github.com/pre-commit/pre-commit-hooks\n",
                ),
            ),
            ("no repos", "ci:\n  x: 1\n".to_string()),
        ];
        for (what, o) in bad {
            assert_eq!(merge(BASE, o, &bumped), Structured::Unsupported, "{what}");
            assert_eq!(merge(BASE, &other, o), Structured::Unsupported, "{what}");
        }
        // Head changed on both sides differently.
        let o = edit(&bumped, "monthly", "weekly");
        let t = edit(&other, "monthly", "quarterly");
        assert_eq!(merge(BASE, &o, &t), Structured::Unsupported);
    }

    #[test]
    fn layouts_and_tail() {
        // pre-commit's sample layout: items at column 0, four-space keys,
        // a top-level key after the list, a comment on the URL, CRLF.
        let base = "repos:\n-   repo: https://x/y  # pinned\n    rev: v1.0.0\n    hooks:\n    -   id: a\nexclude: ^docs/\n";
        let o = base.replace("v1.0.0", "v1.2.0");
        let t = base.replace("v1.0.0", "v1.1.0").replace("^docs/", "^doc/");
        let want = o.replace("^docs/", "^doc/");
        assert_eq!(merge(base, &o, &t), Structured::Clean(want.clone()));
        let crlf = |s: &str| s.replace('\n', "\r\n");
        assert_eq!(
            merge(&crlf(base), &crlf(&o), &crlf(&t)),
            Structured::Clean(crlf(&want))
        );
        let format = super::super::format_for(Path::new("sub/.pre-commit-config.yaml"));
        assert_eq!(format, Some(super::super::Format::PreCommit));
    }

    #[test]
    fn rev_values() {
        let rev = |value, frozen| Some(Rev { value, frozen });
        let cases = [
            ("    rev: v1.2.3\n", rev("v1.2.3", None)),
            ("    rev: 'v1.2.3'  # x\n", rev("v1.2.3", None)),
            ("    rev: \"v1\"\r\n", rev("v1", None)),
            (
                "    rev: abc123  # frozen: v1.2.3\n",
                rev("abc123", Some("v1.2.3")),
            ),
            (
                "    rev: abc123 #frozen:v1.2.3\r\n",
                rev("abc123", Some("v1.2.3")),
            ),
            (
                "    rev: 'abc123'  # frozen: v1  \n",
                rev("abc123", Some("v1")),
            ),
            ("    rev: abc123  # frozen: v1 or v2\n", rev("abc123", None)),
            ("    rev: abc123  # frozen:\n", rev("abc123", None)),
            ("    rev: abc123  # not frozen: v1\n", rev("abc123", None)),
            ("    rev: v1 v2\n", None),
            ("    rev:v1\n", None),
            ("    revision: v1\n", None),
            ("      rev: v1\n", None),
            ("    rev: ''\n", None),
        ];
        for (line, want) in cases {
            assert_eq!(rev_value(line, 4), want, "{line:?}");
        }
    }

    const SHA_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
    const SHA_C: &str = "cccccccccccccccccccccccccccccccccccccccc";

    /// `pre-commit autoupdate --freeze` on both sides: the frozen tags
    /// decide, and the winner's sha and comment travel together.
    #[test]
    fn frozen_pins() {
        let ruff = |rev: &str| edit(BASE, "rev: v0.3.5", &format!("rev: {rev}"));
        let pin = |sha: &str, tag: &str| ruff(&format!("{sha}  # frozen: {tag}"));
        let base_frozen = pin(SHA_A, "v0.3.5");
        // (base, ours, theirs, expected) where expected None is a conflict.
        let cases: Vec<(&str, String, String, String, Option<String>)> = vec![
            (
                "theirs higher",
                base_frozen.clone(),
                pin(SHA_B, "v0.4.0"),
                pin(SHA_C, "v0.5.0"),
                Some(pin(SHA_C, "v0.5.0")),
            ),
            (
                "ours higher",
                base_frozen.clone(),
                pin(SHA_C, "v0.5.0"),
                pin(SHA_B, "v0.4.0"),
                Some(pin(SHA_C, "v0.5.0")),
            ),
            (
                "the higher tag on the lower-sorting sha",
                base_frozen.clone(),
                pin(SHA_C, "v0.4.0"),
                pin(SHA_B, "v0.5.0"),
                Some(pin(SHA_B, "v0.5.0")),
            ),
            (
                "abbreviated shas, other comment spacing",
                base_frozen.clone(),
                ruff("bbbbbbb # frozen: v0.4.0"),
                ruff("ccccccc #frozen: v0.5.0"),
                Some(ruff("ccccccc #frozen: v0.5.0")),
            ),
            (
                "a plain-tag base, both sides froze",
                BASE.to_string(),
                pin(SHA_B, "v0.4.0"),
                pin(SHA_C, "v0.5.0"),
                Some(pin(SHA_C, "v0.5.0")),
            ),
            (
                "quoted shas",
                base_frozen.clone(),
                ruff(&format!("'{SHA_B}'  # frozen: v0.4.0")),
                ruff(&format!("'{SHA_C}'  # frozen: v0.5.0")),
                Some(ruff(&format!("'{SHA_C}'  # frozen: v0.5.0"))),
            ),
            (
                "frozen comment missing on ours",
                base_frozen.clone(),
                ruff(SHA_B),
                pin(SHA_C, "v0.5.0"),
                None,
            ),
            (
                "frozen comment missing on theirs",
                base_frozen.clone(),
                pin(SHA_B, "v0.5.0"),
                ruff(&format!("{SHA_C}  # v0.4.0")),
                None,
            ),
            (
                "one side frozen, the other a plain tag",
                base_frozen.clone(),
                ruff("v0.5.0"),
                pin(SHA_C, "v0.4.0"),
                None,
            ),
            (
                "same tag, different shas (a moved tag)",
                base_frozen.clone(),
                pin(SHA_B, "v0.4.0"),
                pin(SHA_C, "v0.4.0"),
                None,
            ),
            (
                "a downgrade on one side",
                pin(SHA_A, "v0.4.0"),
                pin(SHA_B, "v0.3.0"),
                pin(SHA_C, "v0.5.0"),
                None,
            ),
            (
                "tags that can't be ordered",
                base_frozen.clone(),
                pin(SHA_B, "0.4.0"),
                pin(SHA_C, "v0.5.0"),
                None,
            ),
            (
                "non-version tags",
                base_frozen.clone(),
                pin(SHA_B, "nightly"),
                pin(SHA_C, "v0.5.0"),
                None,
            ),
            (
                "a base sha without a frozen tag",
                ruff(SHA_A),
                pin(SHA_B, "v0.4.0"),
                pin(SHA_C, "v0.5.0"),
                None,
            ),
            (
                "a frozen comment on a tag, not a sha",
                base_frozen.clone(),
                ruff("v9.0.0  # frozen: v0.4.0"),
                pin(SHA_C, "v0.5.0"),
                None,
            ),
        ];
        for (what, b, o, t, want) in cases {
            let got = merge(&b, &o, &t);
            match want {
                Some(w) => {
                    assert_eq!(got, Structured::Clean(w.clone()), "{what}");
                    assert_eq!(driver(&b, &o, &t), MergeOutcome::Clean(w), "{what}");
                }
                None => {
                    assert!(got.is_conflict(), "{what}: {got:?}");
                    let out = driver(&b, &o, &t);
                    assert!(out.conflicts() > 0, "{what}: {out:?}");
                }
            }
        }
    }

    /// A real `--freeze` layout: both branches ran
    /// `pre-commit autoupdate --freeze`; the line merge conflicts, the driver
    /// keeps the higher frozen tag with its own sha.
    #[test]
    fn precommit_both_autoupdate_frozen() {
        let [b, o, t] = fixture("both_autoupdate_frozen");
        assert!(!git(&b, &o, &t).is_clean());
        let want = fixture_file("both_autoupdate_frozen", "expected");
        assert!(want.contains("  # frozen: v0.6.2\n"));
        assert_eq!(driver(&b, &o, &t), MergeOutcome::Clean(want.clone()));
        assert_eq!(driver(&b, &t, &o), MergeOutcome::Clean(want));
    }

    /// One branch froze its pins, the other bumped the plain tag: no
    /// guessed merge.
    #[test]
    fn precommit_frozen_against_plain_conflicts() {
        let [b, o, t] = fixture("frozen_vs_plain");
        assert!(merge(&b, &o, &t).is_conflict());
        let out = driver(&b, &o, &t);
        assert!(out.conflicts() > 0, "{out:?}");
        assert!(out.text().contains("<<<<<<< ours\n"));
    }
}
