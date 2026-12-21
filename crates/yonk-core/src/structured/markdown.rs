//! Section-wise merge for Markdown files (`README.md`, `docs/*.md`, ...).
//!
//! Parallel edits to docs usually touch different sections, yet the line
//! merge conflicts as soon as two edits are close, and always when both
//! sides append a new section at the end of the file. Here each version is
//! split into sections at ATX headings (`#` to `######`, outside fenced code
//! blocks and HTML comments); a `---` front matter block at the top is one
//! more section. Sections are matched by heading path (the chain of headings
//! above them, with levels) and each matched section is merged with the line
//! merge. Sections added on one side are kept where that side put them;
//! sections added at the same place on both sides are kept ours first, then
//! theirs. A section whose heading changed on one side (renamed, another
//! level, or under a renamed parent) is matched to its base section by
//! position and body (it must keep at least half of the base body's
//! non-blank lines), so the other side's edits to it still merge. When the
//! front matter conflicts line by line and every line of it is a flat
//! `key: value` pair, it is merged key by key.
//!
//! Only a merge the line merge itself can't do cleanly is attempted: when
//! git's merge is clean, the result is [`Structured::Unsupported`] and the
//! caller's line merge writes git's answer. Otherwise the result is
//! [`Structured::Conflict`] (and the caller writes the line merge's
//! conflicts, exactly as git would) when:
//!
//! - a section merges with conflicts on its own;
//! - a section is removed (or replaced by one that doesn't keep its body) on
//!   one side and edited on the other;
//! - the front matter changes the same key differently on both sides (or
//!   isn't flat enough to merge by key).
//!
//! [`Structured::Unsupported`] (the plain line merge) for anything this merge
//! can't vouch for: an unterminated front matter block, a heading path that
//! appears twice in one version, sections reordered on one side, the same
//! new heading path added on both sides with different text, or a result
//! that doesn't re-parse into exactly the sections that were written.
//! So the outcome is never worse than git's: a clean merge, or git's own
//! conflicts.

use super::Structured;
use crate::line::{self, Labels};
use std::collections::HashMap;

/// Does a file name look like a Markdown file this merge handles?
/// Changelogs (`CHANGELOG.md`, `HISTORY.md`, ...) belong to the changelog
/// merge and are excluded.
pub fn is_markdown_name(name: &str) -> bool {
    let Some((_, ext)) = name.rsplit_once('.') else {
        return false;
    };
    (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
        && !super::changelog::is_changelog_name(name)
}

/// Merge three versions of a Markdown file with the default line diff.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    merge_with(base, ours, theirs, line::DiffAlgorithm::default())
}

/// [`merge`], with the caller's line diff (it decides whether git's merge
/// is clean, and merges each section).
pub fn merge_with(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    let opts = &line::MergeOptions {
        diff_algorithm,
        ..line::MergeOptions::default()
    };
    let labels = Labels::default();
    if line::merge_lines_with_options(base, ours, theirs, &labels, opts).is_clean() {
        return Structured::Unsupported;
    }
    match merge_sections(base, ours, theirs, opts) {
        Ok(s) => s,
        Err(Unsupported) => Structured::Unsupported,
    }
}

/// Marker for "leave this to the line merge".
#[derive(Debug)]
struct Unsupported;

/// One section: its heading path key and its text (heading line included).
struct Section<'a> {
    key: String,
    text: &'a str,
}

/// Key of the front matter section (no heading path can produce it: heading
/// keys start with a level digit).
const FRONT_MATTER: &str = "\u{0}front-matter";
/// Key of the text before the first heading.
const PREAMBLE: &str = "";

/// Split `text` into sections. Every version has a preamble section (maybe
/// empty) after the front matter, if any.
fn parse(text: &str) -> Result<Vec<Section<'_>>, Unsupported> {
    let mut sections = Vec::new();
    let mut pos = 0;
    let mut lines = text.split_inclusive('\n').peekable();
    if lines.peek().map(|l| l.trim_end()) == Some("---") {
        pos += lines.next().map_or(0, str::len);
        loop {
            let Some(l) = lines.next() else {
                return Err(Unsupported);
            };
            pos += l.len();
            let t = l.trim_end();
            if t == "---" || t == "..." {
                break;
            }
        }
        sections.push(Section {
            key: FRONT_MATTER.to_owned(),
            text: &text[..pos],
        });
    }
    let mut start = pos;
    let mut key = PREAMBLE.to_owned();
    let mut path: Vec<(usize, &str)> = Vec::new();
    let mut fence: Option<(u8, usize)> = None;
    let mut in_comment = false;
    for l in lines {
        let line_start = pos;
        pos += l.len();
        let t = l.trim_end_matches(['\n', '\r']);
        if let Some((ch, len)) = fence {
            if closes_fence(t, ch, len) {
                fence = None;
            }
            continue;
        }
        if in_comment {
            in_comment = !t.contains("-->");
            continue;
        }
        if let Some(f) = opens_fence(t) {
            fence = Some(f);
            continue;
        }
        let s = t.trim_start_matches(' ');
        if t.len() - s.len() <= 3 && s.starts_with("<!--") && !s[4..].contains("-->") {
            in_comment = true;
            continue;
        }
        let Some((level, title)) = heading(t) else {
            continue;
        };
        sections.push(Section {
            key: std::mem::take(&mut key),
            text: &text[start..line_start],
        });
        start = line_start;
        while path.last().is_some_and(|&(l, _)| l >= level) {
            path.pop();
        }
        path.push((level, title));
        for (i, (l, t)) in path.iter().enumerate() {
            if i > 0 {
                key.push('\u{1e}');
            }
            key.push(char::from(b'0' + *l as u8));
            key.push('\u{1f}');
            key.push_str(t);
        }
    }
    sections.push(Section {
        key,
        text: &text[start..],
    });
    Ok(sections)
}

/// An ATX heading: its level and title, without the closing `#`s.
fn heading(line: &str) -> Option<(usize, &str)> {
    let s = line.trim_start_matches(' ');
    if line.len() - s.len() > 3 {
        return None;
    }
    let level = s.bytes().take_while(|&b| b == b'#').count();
    if !(1..=6).contains(&level) {
        return None;
    }
    let rest = &s[level..];
    if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    let mut title = rest.trim_matches([' ', '\t']);
    let stripped = title.trim_end_matches('#');
    if stripped.is_empty() || stripped.ends_with([' ', '\t']) {
        title = stripped.trim_end_matches([' ', '\t']);
    }
    Some((level, title))
}

/// A fenced code block opener: fence character and length.
fn opens_fence(line: &str) -> Option<(u8, usize)> {
    let s = line.trim_start_matches(' ');
    if line.len() - s.len() > 3 {
        return None;
    }
    let ch = *s.as_bytes().first()?;
    if ch != b'`' && ch != b'~' {
        return None;
    }
    let len = s.bytes().take_while(|&b| b == ch).count();
    if len < 3 || (ch == b'`' && s[len..].contains('`')) {
        return None;
    }
    Some((ch, len))
}

/// Does `line` close a fence opened with `len` times `ch`?
fn closes_fence(line: &str, ch: u8, len: usize) -> bool {
    let s = line.trim_start_matches(' ');
    if line.len() - s.len() > 3 {
        return false;
    }
    let n = s.bytes().take_while(|&b| b == ch).count();
    n >= len && s[n..].trim().is_empty()
}

/// A conflict in the section `key`, named by its own heading (without the
/// `#`s): `(top)` before the first heading, `(front matter)` for YAML front
/// matter.
fn clash(key: &str) -> Structured {
    match key {
        PREAMBLE => Structured::conflict_on("(top)"),
        FRONT_MATTER => Structured::conflict_on("(front matter)"),
        _ => Structured::conflict_on(key.rsplit('\u{1f}').next().unwrap_or(key)),
    }
}

/// Each section's position by key; a key twice in one version is unsupported.
fn index<'s>(sections: &'s [Section<'_>]) -> Result<HashMap<&'s str, usize>, Unsupported> {
    let mut by_key = HashMap::with_capacity(sections.len());
    for (i, s) in sections.iter().enumerate() {
        if by_key.insert(s.key.as_str(), i).is_some() {
            return Err(Unsupported);
        }
    }
    Ok(by_key)
}

/// Each section of `side`: the base section it stands for, by heading path.
fn match_by_key(side: &[Section<'_>], base: &HashMap<&str, usize>) -> Vec<Option<usize>> {
    side.iter()
        .map(|s| base.get(s.key.as_str()).copied())
        .collect()
}

/// Match sections whose heading changed on one side (renamed, or moved to
/// another level, or under a renamed parent) to their base section, by
/// position and body. Between two sections matched by heading path (or the
/// file's ends), the base sections missing from `side` and the sections
/// `side` added there are paired in order, only when there are as many of
/// each and every pair keeps at least half of the base body's non-blank
/// lines; otherwise none of that run is paired (they stay removed and
/// added).
fn pair_renames(base: &[Section<'_>], side: &[Section<'_>], m: &mut [Option<usize>]) {
    let mut taken = vec![false; base.len()];
    for b in m.iter().flatten() {
        taken[*b] = true;
    }
    let mut prev: Option<usize> = None;
    let mut run: Vec<usize> = Vec::new();
    for i in 0..=side.len() {
        let anchor = if i == side.len() {
            Some(base.len())
        } else {
            m[i]
        };
        let Some(b) = anchor else {
            run.push(i);
            continue;
        };
        let lo = prev.map_or(0, |p| p + 1);
        if !run.is_empty()
            && b >= lo
            && b - lo == run.len()
            && run
                .iter()
                .enumerate()
                .all(|(k, &j)| !taken[lo + k] && same_section(&base[lo + k], &side[j]))
        {
            for (k, &j) in run.iter().enumerate() {
                m[j] = Some(lo + k);
            }
        }
        run.clear();
        prev = Some(b);
    }
}

/// Could `side` be `base` with its heading line changed? Both are heading
/// sections, and `side` keeps at least half of the base body's non-blank
/// lines (a body with none can't be told apart, so never).
fn same_section(base: &Section<'_>, side: &Section<'_>) -> bool {
    let special = |k: &str| k == PREAMBLE || k == FRONT_MATTER;
    if special(&base.key) || special(&side.key) {
        return false;
    }
    fn body(t: &str) -> Vec<&str> {
        t.lines()
            .skip(1)
            .map(str::trim_end)
            .filter(|l| !l.trim().is_empty())
            .collect()
    }
    let b = body(base.text);
    if b.is_empty() {
        return false;
    }
    let mut left: HashMap<&str, usize> = HashMap::new();
    for l in body(side.text) {
        *left.entry(l).or_default() += 1;
    }
    let kept = b
        .iter()
        .filter(|l| match left.get_mut(*l) {
            Some(n) if *n > 0 => {
                *n -= 1;
                true
            }
            _ => false,
        })
        .count();
    kept * 2 >= b.len()
}

/// The sections a side added, by gap: `gaps[g]` holds the new sections
/// placed after base section `g - 1` (`gaps[0]`: before the first). Base
/// sections must keep their base order (a move is unsupported).
fn gaps(m: &[Option<usize>], base_len: usize) -> Result<Vec<Vec<usize>>, Unsupported> {
    let mut gaps = vec![Vec::new(); base_len + 1];
    let mut gap = 0;
    for (i, b) in m.iter().enumerate() {
        match *b {
            Some(b) if b + 1 > gap => gap = b + 1,
            Some(_) => return Err(Unsupported),
            None => gaps[gap].push(i),
        }
    }
    Ok(gaps)
}

/// For each base section, the side section matched to it.
fn reverse(m: &[Option<usize>], base_len: usize) -> Vec<Option<usize>> {
    let mut r = vec![None; base_len];
    for (i, b) in m.iter().enumerate() {
        if let Some(b) = *b {
            r[b] = Some(i);
        }
    }
    r
}

/// Does `text` end with a blank line?
fn ends_blank(text: &str) -> bool {
    text.ends_with("\n\n") || text.ends_with("\n\r\n")
}

/// The merged text, built section by section.
struct Out<'k> {
    text: String,
    keys: Vec<&'k str>,
    /// The last section written was the last of its version, and that
    /// version separates sections with a blank line: the next section needs
    /// one (two sides appending at the end of a file).
    needs_blank: bool,
}

impl<'k> Out<'k> {
    fn push(&mut self, key: &'k str, text: &str, needs_blank: bool) -> Result<(), Unsupported> {
        if !self.text.is_empty() && !text.is_empty() {
            if !self.text.ends_with('\n') {
                // A section without a final newline would glue lines.
                return Err(Unsupported);
            }
            if self.needs_blank && !ends_blank(&self.text) {
                let eol = if self.text.ends_with("\r\n") {
                    "\r\n"
                } else {
                    "\n"
                };
                self.text.push_str(eol);
            }
        }
        self.text.push_str(text);
        self.keys.push(key);
        if !text.is_empty() {
            self.needs_blank = needs_blank;
        }
        Ok(())
    }
}

/// Is section `i` the last of `side`, with the one before it ending in a
/// blank line?
fn last_with_blank_before(side: &[Section<'_>], i: usize) -> bool {
    i + 1 == side.len() && i > 0 && ends_blank(side[i - 1].text) && !ends_blank(side[i].text)
}

/// The sections each side added, to write gap by gap.
struct Inserts<'a, 's> {
    o: &'a [Section<'s>],
    t: &'a [Section<'s>],
    og: &'a [Vec<usize>],
    tg: &'a [Vec<usize>],
    skip_theirs: &'a [bool],
}

impl<'a> Inserts<'a, '_> {
    fn write(&self, out: &mut Out<'a>, gap: usize) -> Result<(), Unsupported> {
        for &i in &self.og[gap] {
            let s = &self.o[i];
            out.push(&s.key, s.text, last_with_blank_before(self.o, i))?;
        }
        for &j in &self.tg[gap] {
            if !self.skip_theirs[j] {
                let s = &self.t[j];
                out.push(&s.key, s.text, last_with_blank_before(self.t, j))?;
            }
        }
        Ok(())
    }
}

// A line diff can see a moved bullet as a deletion and insertion, then
// silently reinsert an item deleted on the other side. Check the surviving
// bullets, and decline ambiguous replacements of the same deleted item.
fn check_bullets(base: &str, ours: &str, theirs: &str, merged: &str) -> Result<(), Unsupported> {
    if ours == theirs || base == ours || base == theirs {
        return Ok(());
    }
    let mut counts = HashMap::<_, [usize; 4]>::new();
    for (i, text) in [base, ours, theirs, merged].into_iter().enumerate() {
        for line in text.lines().map(str::trim_start) {
            if ["- ", "* ", "+ "].iter().any(|p| line.starts_with(p)) {
                counts.entry(line).or_default()[i] += 1;
            }
        }
    }
    let mut both_removed = false;
    let mut added = false;
    for [b, o, t, m] in counts.into_values() {
        both_removed |= o < b && t < b;
        added |= o > b || t > b;
        let expected = if o == b {
            t
        } else if t == b || o == t {
            o
        } else {
            return Err(Unsupported);
        };
        if m != expected {
            return Err(Unsupported);
        }
    }
    if both_removed && added {
        return Err(Unsupported);
    }
    Ok(())
}

fn merge_sections(
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
) -> Result<Structured, Unsupported> {
    let (b, o, t) = (parse(base)?, parse(ours)?, parse(theirs)?);
    let (bi, oi) = (index(&b)?, index(&o)?);
    index(&t)?;
    let (mut om, mut tm) = (match_by_key(&o, &bi), match_by_key(&t, &bi));
    pair_renames(&b, &o, &mut om);
    pair_renames(&b, &t, &mut tm);
    let (og, tg) = (gaps(&om, b.len())?, gaps(&tm, b.len())?);
    let (orev, trev) = (reverse(&om, b.len()), reverse(&tm, b.len()));
    // An unmatched addition can be a moved or rewritten section. If both
    // sides lost the original path, treating it as deleted could resurrect
    // a deletion or emit two copies under different parents.
    if (om.contains(&None) || tm.contains(&None))
        && orev
            .iter()
            .zip(&trev)
            .any(|(a, b)| a.is_none() && b.is_none())
    {
        return Err(Unsupported);
    }
    // The same new heading path on both sides: written once if identical,
    // otherwise left to the line merge. A renamed section whose new heading
    // path the other side added (or renamed another section to) is too.
    let mut skip_theirs = vec![false; t.len()];
    for (j, s) in t.iter().enumerate() {
        if bi.contains_key(s.key.as_str()) {
            continue;
        }
        if let Some(&i) = oi.get(s.key.as_str()) {
            if om[i].is_some() || tm[j].is_some() || o[i].text != s.text {
                return Err(Unsupported);
            }
            skip_theirs[j] = true;
        }
    }

    let labels = Labels::default();
    let mut out = Out {
        text: String::with_capacity(ours.len().max(theirs.len()) + theirs.len() / 4),
        keys: Vec::with_capacity(b.len() + o.len() + t.len()),
        needs_blank: false,
    };
    let ins = Inserts {
        o: &o,
        t: &t,
        og: &og,
        tg: &tg,
        skip_theirs: &skip_theirs,
    };
    ins.write(&mut out, 0)?;
    for (g, bs) in b.iter().enumerate() {
        let key = bs.key.as_str();
        match (orev[g], trev[g]) {
            (Some(i), Some(j)) => {
                let blank = last_with_blank_before(&o, i) || last_with_blank_before(&t, j);
                let m =
                    line::merge_lines_with_options(bs.text, o[i].text, t[j].text, &labels, opts);
                let text = if m.is_clean() {
                    check_bullets(bs.text, o[i].text, t[j].text, &m.text)?;
                    m.text
                } else if key == FRONT_MATTER {
                    match merge_front_matter(bs.text, o[i].text, t[j].text) {
                        Some(text) => text,
                        None => return Ok(clash(key)),
                    }
                } else {
                    return Ok(clash(key));
                };
                // A heading changed on one side: the section's new path.
                let (ok, tk) = (o[i].key.as_str(), t[j].key.as_str());
                let new_key = match (ok != key, tk != key) {
                    (true, true) if ok != tk => return Err(Unsupported),
                    (true, _) => ok,
                    (false, true) => tk,
                    (false, false) => key,
                };
                out.push(new_key, &text, blank)?;
            }
            // Removed on one side: fine if the other side left it alone, a
            // conflict if it edited it.
            (Some(i), None) if o[i].text != bs.text => return Ok(clash(key)),
            (None, Some(j)) if t[j].text != bs.text => return Ok(clash(key)),
            _ => {}
        }
        ins.write(&mut out, g + 1)?;
    }

    // The result must split into exactly the sections written.
    let check = parse(&out.text)?;
    if check.len() != out.keys.len() || check.iter().zip(&out.keys).any(|(s, k)| s.key != *k) {
        return Err(Unsupported);
    }
    Ok(Structured::Clean(out.text))
}

/// One `key: value` line of a front matter block.
struct Entry<'a> {
    key: &'a str,
    line: &'a str,
}

/// Split a front matter block into its delimiter lines and its entries,
/// only when every line between the delimiters is a flat, one-line YAML
/// `key: value` pair with a distinct key: no indentation, list items,
/// comments, block scalars, anchors, aliases or unclosed quotes and
/// brackets, so that each key's line is the whole of its value.
fn front_matter_entries(text: &str) -> Option<(&str, Vec<Entry<'_>>, &str)> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let (&open, rest) = lines.split_first()?;
    let (&close, inner) = rest.split_last()?;
    let mut entries: Vec<Entry<'_>> = Vec::with_capacity(inner.len());
    for &line in inner {
        let t = line.trim_end_matches(['\n', '\r']);
        let (key, value) = t.split_once(':')?;
        let flat_key = !key.is_empty()
            && key
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-' | b'.'));
        if !flat_key || !(value.is_empty() || value.starts_with([' ', '\t'])) {
            return None;
        }
        let v = value.trim();
        let closed =
            |open: char, close: char| !v.starts_with(open) || (v.len() >= 2 && v.ends_with(close));
        if v.starts_with(['|', '>', '&', '*', '!', '#', '%', '@', '`'])
            || !closed('"', '"')
            || !closed('\'', '\'')
            || !closed('[', ']')
            || !closed('{', '}')
            || entries.iter().any(|e| e.key == key)
        {
            return None;
        }
        entries.push(Entry { key, line });
    }
    Some((open, entries, close))
}

/// Merge three front matter blocks key by key, when the line merge
/// conflicts: each key changed on one side takes that side's line; keys
/// added on one side are kept where that side put them (ours first when
/// both add after the same key). `None` (a conflict) for anything else:
/// a key changed differently on both sides, removed on one side and
/// changed on the other, added on both with different lines, keys
/// reordered, different delimiters, or a block that isn't flat.
fn merge_front_matter(base: &str, ours: &str, theirs: &str) -> Option<String> {
    let (bo, b, bc) = front_matter_entries(base)?;
    let (oo, o, oc) = front_matter_entries(ours)?;
    let (to, t, tc) = front_matter_entries(theirs)?;
    if bo != oo || bo != to || bc != oc || bc != tc {
        return None;
    }
    let find = |es: &[Entry<'_>], k: &str| es.iter().position(|e| e.key == k);
    // Added keys by gap after base key `g - 1`, base keys in base order.
    let added = |side: &[Entry<'_>]| -> Option<Vec<Vec<usize>>> {
        let mut gaps = vec![Vec::new(); b.len() + 1];
        let mut gap = 0;
        for (i, e) in side.iter().enumerate() {
            match find(&b, e.key) {
                Some(g) if g + 1 > gap => gap = g + 1,
                Some(_) => return None,
                None => gaps[gap].push(i),
            }
        }
        Some(gaps)
    };
    let (og, tg) = (added(&o)?, added(&t)?);
    let mut out = String::with_capacity(ours.len().max(theirs.len()) + theirs.len() / 4);
    out.push_str(bo);
    let write_added = |out: &mut String, g: usize| -> Option<()> {
        for &i in &og[g] {
            out.push_str(o[i].line);
        }
        for &j in &tg[g] {
            match find(&o, t[j].key) {
                Some(i) if o[i].line == t[j].line => {}
                Some(_) => return None,
                None => out.push_str(t[j].line),
            }
        }
        Some(())
    };
    write_added(&mut out, 0)?;
    for (g, be) in b.iter().enumerate() {
        let ol = find(&o, be.key).map(|i| o[i].line);
        let tl = find(&t, be.key).map(|j| t[j].line);
        let line = match (ol, tl) {
            (Some(ol), Some(tl)) if ol == be.line || ol == tl => Some(tl),
            (Some(ol), Some(tl)) if tl == be.line => Some(ol),
            (Some(_), Some(_)) => return None,
            (Some(l), None) | (None, Some(l)) if l == be.line => None,
            (Some(_), None) | (None, Some(_)) => return None,
            (None, None) => None,
        };
        if let Some(line) = line {
            out.push_str(line);
        }
        write_added(&mut out, g + 1)?;
    }
    out.push_str(bc);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
    use std::path::{Path, PathBuf};

    fn fixtures() -> Vec<PathBuf> {
        let dir = crate::test_support::manifest_dir().join("src/structured/fixtures/markdown");
        let mut dirs: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .collect();
        dirs.sort();
        dirs
    }

    struct Case {
        path: String,
        base: String,
        ours: String,
        theirs: String,
    }

    fn load(dir: &Path) -> Case {
        load_ext(dir, "")
    }

    /// A case whose files carry `ext` (`base<ext>`, ...).
    fn load_ext(dir: &Path, ext: &str) -> Case {
        let read = |f: &str| std::fs::read_to_string(dir.join(format!("{f}{ext}"))).unwrap();
        Case {
            path: std::fs::read_to_string(dir.join("path"))
                .unwrap()
                .trim()
                .to_owned(),
            base: read("base"),
            ours: read("ours"),
            theirs: read("theirs"),
        }
    }

    fn fixture(name: &str) -> (Case, PathBuf) {
        let dir = crate::test_support::manifest_dir()
            .join("src/structured/fixtures/markdown")
            .join(name);
        (load(&dir), dir)
    }

    fn report(c: &Case) -> crate::merge::MergeReport {
        merge_files_report(
            Path::new(&c.path),
            &c.base,
            &c.ours,
            &c.theirs,
            &MergeOptions::default(),
        )
        .unwrap()
    }

    fn git_line(c: &Case) -> line::LineMerge {
        line::merge_lines(&c.base, &c.ours, &c.theirs, &Labels::default())
    }

    #[test]
    fn markdown_disjoint_sections_merge_clean() {
        // (fixture, what it covers)
        let table = [
            (
                "disjoint_edits_and_appends",
                "edits in two sections, both sides add a section at the end",
            ),
            (
                "headings_in_code_fences",
                "`#` lines inside ``` and ~~~ fences (and a nested fence) are not headings",
            ),
            (
                "front_matter_and_appends",
                "front matter edited on one side, a section on the other",
            ),
            (
                "removed_section_and_appends",
                "a section removed on one side, sections added on both",
            ),
            (
                "rename_vs_edit_merges",
                "a heading renamed on one side, its body edited on the other",
            ),
        ];
        for (name, what) in table {
            let (c, dir) = fixture(name);
            let want = std::fs::read_to_string(dir.join("expected")).unwrap();
            assert!(!git_line(&c).is_clean(), "{name}: git merges it already");
            let r = report(&c);
            assert_eq!(r.outcome, MergeOutcome::Clean(want), "{name}: {what}");
            assert_eq!(r.strategy, MergeStrategy::Entity, "{name}");
        }
        // Every fixture with an `expected` file is in the table.
        let with_expected = fixtures()
            .iter()
            .filter(|d| d.join("expected").exists())
            .count();
        assert_eq!(with_expected, table.len());
    }

    #[test]
    fn markdown_same_section_conflicts() {
        let (c, _) = fixture("same_section_conflict");
        assert!(merge(&c.base, &c.ours, &c.theirs).is_conflict());
        let r = report(&c);
        let git = git_line(&c);
        assert!(!git.is_clean());
        assert_eq!(
            r.outcome,
            MergeOutcome::Conflict {
                merged: git.text,
                conflicts: git.conflicts
            }
        );
        // Each conflict style and marker size is passed through.
        let opts = MergeOptions {
            line: line::MergeOptions {
                style: line::ConflictStyle::Diff3,
                marker_size: 9,
                ..line::MergeOptions::default()
            },
            ..MergeOptions::default()
        };
        let r = merge_files_report(Path::new(&c.path), &c.base, &c.ours, &c.theirs, &opts).unwrap();
        let git = line::merge_lines_with_options(
            &c.base,
            &c.ours,
            &c.theirs,
            &Labels::default(),
            &opts.line,
        );
        assert_eq!(r.outcome.text(), git.text);
    }

    /// `git merge-file -p` conflict count, when git is installed.
    fn real_git_conflicts(c: &Case) -> Option<usize> {
        let dir = std::env::temp_dir().join(format!(
            "yonk-md-{}-{}",
            std::process::id(),
            c.path.replace('/', "_")
        ));
        std::fs::create_dir_all(&dir).ok()?;
        let files = [("o", &c.ours), ("b", &c.base), ("t", &c.theirs)];
        for (f, text) in files {
            std::fs::write(dir.join(f), text).ok()?;
        }
        let out = std::process::Command::new("git")
            .args(["merge-file", "-p", "o", "b", "t"])
            .current_dir(&dir)
            .output()
            .ok();
        let _ = std::fs::remove_dir_all(&dir);
        let code = out?.status.code()?;
        usize::try_from(code).ok().filter(|&n| n < 127)
    }

    #[test]
    fn markdown_never_worse_than_git() {
        let dirs = fixtures();
        assert!(dirs.len() >= 6);
        for dir in dirs {
            let c = load(&dir);
            let yonk = report(&c).outcome.conflicts();
            let git = git_line(&c).conflicts;
            assert!(yonk <= git, "{dir:?}: yonk {yonk} > line merge {git}");
            // The same under histogram (`git merge`'s diff).
            let opts = MergeOptions {
                line: line::MergeOptions {
                    diff_algorithm: line::DiffAlgorithm::Histogram,
                    ..line::MergeOptions::default()
                },
                ..MergeOptions::default()
            };
            let h = merge_files_report(Path::new(&c.path), &c.base, &c.ours, &c.theirs, &opts)
                .unwrap()
                .outcome
                .conflicts();
            let hg = line::merge_lines_with_options(
                &c.base,
                &c.ours,
                &c.theirs,
                &Labels::default(),
                &opts.line,
            )
            .conflicts;
            assert!(h <= hg, "{dir:?}: histogram yonk {h} > line merge {hg}");
            if let Some(real) = real_git_conflicts(&c) {
                assert!(yonk <= real, "{dir:?}: yonk {yonk} > git merge-file {real}");
            }
            let expect_conflict = dir.join("expect_conflict").exists();
            assert_eq!(yonk > 0, expect_conflict, "{dir:?}");
            if expect_conflict {
                // Conflicts are git's own, byte for byte.
                assert_eq!(report(&c).outcome.text(), git_line(&c).text, "{dir:?}");
            }
        }
    }

    #[test]
    fn rename_on_one_side_edit_on_the_other() {
        let (c, _) = fixture("rename_vs_edit_merges");
        // Renamed by ours, its body edited by theirs: matched by position and
        // body, the heading is ours and the body theirs.
        let Structured::Clean(text) = merge(&c.base, &c.ours, &c.theirs) else {
            panic!("rename and edit should merge");
        };
        assert!(text.contains("## Getting started\n\nCall `widget()` and pass an options object."));
        assert!(!text.contains("## Usage"));
        // Removed on one side, edited on the other: still a conflict.
        let theirs = c.theirs.clone();
        let ours = c
            .base
            .replace("## Usage\n\nCall `widget()` and pass options.\n\n", "")
            + "\n## FAQ\n\nAsk.\n";
        assert!(merge(&c.base, &ours, &theirs).is_conflict());
        // Renamed and its body rewritten (no longer the same section), edited
        // on the other side: removed and added, so a conflict.
        let ours = c.ours.replace(
            "Call `widget()` and pass options.",
            "Import it first.\n\nThen read the guide.",
        );
        assert!(merge(&c.base, &ours, &theirs).is_conflict());
        // Renamed differently on both sides: the line merge's conflict.
        let theirs = c.theirs.replace("## Usage", "## How to use");
        assert!(merge(&c.base, &c.ours, &theirs).is_conflict());
        // Without the parallel appends git merges it cleanly: its answer stands.
        let ours = c.base.replace("## Usage", "## Getting started");
        let theirs = c
            .base
            .replace("and pass options.", "and pass an options object.");
        assert_eq!(merge(&c.base, &ours, &theirs), Structured::Unsupported);
    }

    /// A fixture from Chart.js (`tests/fixtures/markdown-chartjs/<name>`), its
    /// files named `base.md` and so on so the fixture corpus runs it too.
    fn chartjs(name: &str) -> (Case, PathBuf) {
        let dir = crate::test_support::manifest_dir()
            .join("../../tests/fixtures/markdown-chartjs")
            .join(name);
        (load_ext(&dir, ".md"), dir)
    }

    /// The fixture merges cleanly to `expected` where git conflicts, under
    /// both line diffs.
    fn assert_chartjs_clean(name: &str) {
        let (c, dir) = chartjs(name);
        let want = std::fs::read_to_string(dir.join("expected.md")).unwrap();
        assert!(!git_line(&c).is_clean(), "{name}: git merges it already");
        if let Some(real) = real_git_conflicts(&c) {
            assert!(real > 0, "{name}: git merge-file merges it already");
        }
        let r = report(&c);
        assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{name}");
        assert_eq!(r.strategy, MergeStrategy::Entity, "{name}");
        let h = merge_with(&c.base, &c.ours, &c.theirs, line::DiffAlgorithm::Histogram);
        assert_eq!(h, Structured::Clean(want), "{name}: histogram");
    }

    #[test]
    fn renamed_heading_on_one_side_merges() {
        // Chart.js merge e9c18f603d130011ec7cc71d0d4123f480884cd0
        // (docs/01-Scales.md): theirs moved the five `#### X Scale` headings
        // to `### X Scale` and edited their bodies; ours added options at
        // the end of `#### Linear Scale`. Git conflicts there; matched by
        // position and body, ours' addition lands under `### Linear Scale`.
        // (The human merge kept a stray `#### Logarithmic Scale`.)
        assert_chartjs_clean("renamed_heading_e9c18f6");
        let (c, dir) = chartjs("renamed_heading_e9c18f6");
        let want = std::fs::read_to_string(dir.join("expected.md")).unwrap();
        assert!(want.contains("### Linear Scale\n"));
        assert!(want.contains("*ticks*.fixedStepSize"));
        assert!(!want.contains("#### "));
        assert!(c.ours.contains("#### Linear Scale"));
    }

    #[test]
    fn front_matter_keys_merge() {
        // Chart.js merge e9c18f603d130011ec7cc71d0d4123f480884cd0
        // (docs/01-Scales.md): theirs is the real second parent, which fixed
        // `title: Getting started` to `title: Scales`. No Chart.js merge
        // edits front matter on both sides, so ours is that file's base with
        // the next key changed and one key added: adjacent lines, a git
        // conflict, merged key by key.
        assert_chartjs_clean("front_matter_keys_e9c18f6");
        let fm = |t: &str| t.split_inclusive('\n').take(5).collect::<String>();
        let (c, _) = chartjs("front_matter_keys_e9c18f6");
        assert_eq!(
            fm(report(&c).outcome.text()),
            "---\ntitle: Scales\nanchor: scale-options\norder: 1\n---\n"
        );
    }

    #[test]
    fn front_matter_merge_by_key_cases() {
        let fm = |lines: &str| format!("---\n{lines}---\n");
        let base = fm("title: A\nanchor: a\nlayout: doc\n");
        // (ours, theirs, merged or None for a conflict)
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            (
                "one key each",
                "title: B\nanchor: a\nlayout: doc\n",
                "title: A\nanchor: b\nlayout: doc\n",
                Some("title: B\nanchor: b\nlayout: doc\n"),
            ),
            (
                "same change on both",
                "title: B\nanchor: b\nlayout: doc\n",
                "title: B\nanchor: a\nlayout: page\n",
                Some("title: B\nanchor: b\nlayout: page\n"),
            ),
            (
                "removed on one side, the other untouched",
                "title: B\nlayout: doc\n",
                "title: A\nanchor: a\nlayout: page\n",
                Some("title: B\nlayout: page\n"),
            ),
            (
                "added on both sides at the same place",
                "title: A\nx: 1\nanchor: b\nlayout: doc\n",
                "title: B\ny: 2\nanchor: a\nlayout: doc\n",
                Some("title: B\nx: 1\ny: 2\nanchor: b\nlayout: doc\n"),
            ),
            (
                "the same key changed differently",
                "title: B\nanchor: a\nlayout: doc\n",
                "title: C\nanchor: a\nlayout: doc\n",
                None,
            ),
            (
                "removed vs changed",
                "anchor: b\nlayout: doc\n",
                "title: C\nanchor: a\nlayout: doc\n",
                None,
            ),
            (
                "the same new key with different values",
                "title: B\nanchor: a\nlayout: doc\nx: 1\n",
                "title: A\nanchor: b\nlayout: doc\nx: 2\n",
                None,
            ),
            (
                "keys reordered",
                "anchor: b\ntitle: A\nlayout: doc\n",
                "title: B\nanchor: a\nlayout: doc\n",
                None,
            ),
            (
                "not flat: a list",
                "title: B\nanchor: a\nlayout: doc\ntags:\n  - x\n",
                "title: A\nanchor: b\nlayout: doc\n",
                None,
            ),
            (
                "not flat: a block scalar",
                "title: |\nanchor: a\nlayout: doc\n",
                "title: A\nanchor: b\nlayout: doc\n",
                None,
            ),
            (
                "not flat: an open quote",
                "title: \"B\nanchor: a\nlayout: doc\n",
                "title: A\nanchor: b\nlayout: doc\n",
                None,
            ),
            (
                "a duplicate key",
                "title: B\ntitle: B\nanchor: a\nlayout: doc\n",
                "title: A\nanchor: b\nlayout: doc\n",
                None,
            ),
        ];
        for (what, o, t, want) in cases {
            let got = merge_front_matter(&base, &fm(o), &fm(t));
            assert_eq!(got, want.map(&fm), "{what}");
        }
        // Different closing delimiters: a conflict.
        let dots = "---\ntitle: A\nanchor: b\nlayout: doc\n...\n";
        assert_eq!(
            merge_front_matter(&base, &fm("title: B\nanchor: a\nlayout: doc\n"), dots),
            None
        );
        // Through the whole merge: a front matter conflict is git's conflict.
        let body = "\n# T\n\ntext\n";
        let whole = |f: &str| format!("{}{body}", fm(f));
        let r = merge(
            &whole("title: A\nanchor: a\nlayout: doc\n"),
            &whole("title: B\nanchor: a\nlayout: doc\n"),
            &whole("title: C\nanchor: a\nlayout: doc\n"),
        );
        assert!(r.is_conflict());
    }

    #[test]
    fn same_section_edits_still_conflict() {
        // Chart.js merge 41c043dd (docs/01-Scales.md): ours and theirs edit
        // the adjacent `*ticks*.min` and `*ticks*.max` rows of one table, in
        // one section. Git conflicts; so does Yonk, with git's own text.
        let (c, _) = chartjs("same_section_41c043d");
        assert!(merge(&c.base, &c.ours, &c.theirs).is_conflict());
        let git = git_line(&c);
        assert!(!git.is_clean());
        assert_eq!(
            report(&c).outcome,
            MergeOutcome::Conflict {
                merged: git.text,
                conflicts: git.conflicts
            }
        );
    }

    #[test]
    fn chartjs_fixtures_never_worse_than_git() {
        let dir = crate::test_support::manifest_dir().join("../../tests/fixtures/markdown-chartjs");
        let mut n = 0;
        for e in std::fs::read_dir(dir).unwrap() {
            let dir = e.unwrap().path();
            let c = load_ext(&dir, ".md");
            let yonk = report(&c).outcome.conflicts();
            assert!(yonk <= git_line(&c).conflicts, "{dir:?}");
            if let Some(real) = real_git_conflicts(&c) {
                assert!(yonk <= real, "{dir:?}: yonk {yonk} > git merge-file {real}");
            }
            assert_eq!(yonk > 0, dir.join("expect_conflict").exists(), "{dir:?}");
            n += 1;
        }
        assert_eq!(n, 3);
    }

    #[test]
    fn moving_the_same_subsection_to_two_parents_does_not_duplicate_it() {
        let base = "# A\n\na\n\n# B\n\nb\n\n## Child\n\nc\n\n";
        let ours = "# A\n\na\n\n## Child\n\nc\n\n# New\n\nn\n\n# B\n\nb\n\n";
        let theirs = "# A\n\na\n\n# B\n\nb\n\n# New\n\nn\n\n## Child\n\nc\n\n";
        assert!(matches!(
            merge_sections(base, ours, theirs, &line::MergeOptions::default()),
            Err(Unsupported)
        ));
    }

    #[test]
    fn both_sides_dropping_a_section_while_adding_others_is_left_to_git() {
        let base = "# A\n\na\n\n# B\n\nb\n\n# C\n\nc\n";
        let ours = "# A\n\na\n\n# C\n\nc\n\n# O\n\no\n";
        let theirs = "# A\n\na\n\n# C\n\nc\n\n# T\n\nt\n";
        assert!(matches!(
            merge_sections(base, ours, theirs, &line::MergeOptions::default()),
            Err(Unsupported)
        ));
    }

    #[test]
    fn reordered_list_does_not_restore_a_deleted_item() {
        let base = "# List\n\n- a\n- b\n- c\n\n# Next\n\nn\n\n";
        let ours = base.replace("- a\n- b", "- b\n- a") + "# Ours\n";
        let theirs = base.replace("- a\n", "") + "# Theirs\n";
        assert!(matches!(
            merge_sections(base, &ours, &theirs, &line::MergeOptions::default()),
            Err(Unsupported)
        ));
    }

    #[test]
    fn section_moved_under_another_parent_is_left_to_git() {
        let (c, _) = fixture("front_matter_and_nested_appends_misparent");
        assert_eq!(merge(&c.base, &c.ours, &c.theirs), Structured::Unsupported);
    }

    const BASE: &str = "# T\n\nintro\n\n## A\n\na\n\n## B\n\nb\n";

    fn appended(text: &str, extra: &str) -> String {
        format!("{text}\n{extra}")
    }

    #[test]
    fn unsupported_inputs_fall_back() {
        let ours = appended(BASE, "## C\n\nc\n");
        let theirs = appended(BASE, "## D\n\nd\n");
        assert!(matches!(merge(BASE, &ours, &theirs), Structured::Clean(_)));
        let cases: &[(&str, String, String)] = &[
            // Unterminated front matter.
            ("front matter", format!("---\nx: 1\n{ours}"), theirs.clone()),
            // The same heading path twice in one version.
            (
                "duplicate",
                appended(&ours, "## A\n\nagain\n"),
                theirs.clone(),
            ),
            // Sections reordered.
            (
                "moved",
                appended(&BASE.replace("## A\n\na\n\n", ""), "## A\n\na\n"),
                theirs.clone(),
            ),
            // The same new section with different text on both sides.
            (
                "same new heading",
                appended(BASE, "## C\n\nc\n"),
                appended(BASE, "## C\n\nC!\n"),
            ),
            // No final newline: the next section would be glued on.
            ("no newline", ours.trim_end().to_owned(), theirs.clone()),
        ];
        for (what, o, t) in cases {
            assert_eq!(merge(BASE, o, t), Structured::Unsupported, "{what}");
        }
    }

    #[test]
    fn identical_new_section_on_both_sides_is_written_once() {
        let ours = appended(BASE, "## C\n\nc\n\n## D\n\nd\n");
        let theirs = appended(BASE, "## C\n\nc\n\n## E\n\ne\n");
        let want = appended(BASE, "## C\n\nc\n\n## D\n\nd\n\n## E\n\ne\n");
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn crlf_files_merge() {
        let crlf = |s: &str| s.replace('\n', "\r\n");
        let base = crlf(BASE);
        let ours = crlf(&appended(BASE, "## C\n\nc\n"));
        let theirs = crlf(&appended(BASE, "## D\n\nd\n"));
        let want = crlf(&appended(BASE, "## C\n\nc\n\n## D\n\nd\n"));
        assert_eq!(merge(&base, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn headings() {
        let cases: &[(&str, Option<(usize, &str)>)] = &[
            ("# A", Some((1, "A"))),
            ("###### Six", Some((6, "Six"))),
            ("####### Seven", None),
            ("#hashtag", None),
            ("   ## Indented ##", Some((2, "Indented"))),
            ("    # code", None),
            ("## C# ", Some((2, "C#"))),
            ("## Closed ###", Some((2, "Closed"))),
            ("#", Some((1, ""))),
            ("## ##", Some((2, ""))),
            ("text # not", None),
        ];
        for (l, want) in cases {
            assert_eq!(heading(l), *want, "{l:?}");
        }
    }

    #[test]
    fn fences_and_comments_hide_headings() {
        let text =
            "# A\n```\n# x\n```\n<!--\n# y\n-->\n~~~~\n~~~\n# z\n~~~~\n## B\n````\n``` \n# w\n";
        let keys: Vec<String> = parse(text).unwrap().into_iter().map(|s| s.key).collect();
        assert_eq!(
            keys,
            ["", "1\u{1f}A", "1\u{1f}A\u{1e}2\u{1f}B"].map(String::from)
        );
        // Sections cover the text exactly.
        let joined: String = parse(text).unwrap().iter().map(|s| s.text).collect();
        assert_eq!(joined, text);
    }

    #[test]
    fn markdown_names() {
        for n in ["README.md", "guide.markdown", "X.MD"] {
            assert!(is_markdown_name(n), "{n}");
        }
        for n in [
            "CHANGELOG.md",
            "History.md",
            "changes.markdown",
            "md",
            "a.mdx",
            "a.txt",
        ] {
            assert!(!is_markdown_name(n), "{n}");
        }
    }
}
