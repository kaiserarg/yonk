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
//! A section the line merge conflicts in is split once more: its tables merge
//! row by row (a row is known by its first cell, and cells compare without
//! their padding) and its lists item by item. Rows both sides add at one place
//! are all kept, ours first. In a table of versions they are kept only when
//! every new row of theirs is a higher version than every new row of ours, and
//! then theirs go on top; otherwise the section stays a conflict, because a
//! person usually has to renumber a row. Lists are paired by position, so it is
//! a conflict when a side keeps no item of a list that both sides changed, or
//! has an item of another list in it. A section can look right on its own while
//! the file is not: when a row or item that one side moved to another section and
//! the other side deleted would come back, the file stays a conflict. The same
//! goes for any other line, also when it only moved past a table or a list. So it
//! does when both sides added one name or one line of text to a section, even
//! where the line merge kept both (one at the top of a table, one at the bottom),
//! and when both took a line of text away and one added another, which may be the
//! same text moved and edited.
//!
//! Only a merge the line merge itself can't do cleanly is attempted: when
//! git's merge is clean, the result is [`Structured::Unsupported`] and the
//! caller's line merge writes git's answer. Otherwise the result is
//! [`Structured::Conflict`] (and the caller writes the line merge's
//! conflicts, exactly as git would) when:
//!
//! - a section merges with conflicts on its own, and its tables and lists
//!   can't be merged by row and item either (a cell or item both sides
//!   changed, the same first cell added twice, a repeated first cell, ...);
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
//!
//! One edit may be in both sides: when all that one side did is change the level
//! of some headings, and the other side makes exactly those changes at the same
//! places and more, the result is that other side verbatim
//! (`holds_heading_levels`). It is asked only when the merge by section isn't
//! clean, and any other change of the smaller side rules it out.
//!
//! **MDX** (`*.mdx`, [`merge_mdx_with`]) follows the same rules, and more
//! conflicts stay, because a section can hold code:
//!
//! - in any version or in the result, a section that doesn't stand on its own:
//!   a JSX tag, `{expression}`, code fence or `import`/`export` block left
//!   open at its end, or anything the scan can't read. This is file-wide: where
//!   a wrapper spans sections, it is unclear if a new one goes in or after it;
//! - an `import`/`export` block that a side removed or edited, or blocks added
//!   on both sides: the other side may use a name that is gone or taken;
//! - a section both sides changed differently that has, in any version, an
//!   `import`/`export` block, an `{expression}` or a tag over several lines.

use super::Structured;
use crate::line::{self, Labels};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Does a file name look like a Markdown file this merge handles?
/// Changelogs (`CHANGELOG.md`, `HISTORY.md`, ...) belong to the changelog
/// merge and are excluded.
pub fn is_markdown_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if ext.eq_ignore_ascii_case("mdx") {
        // The changelog merge doesn't know `.mdx`, so ask about the `.md` name.
        return !super::changelog::is_changelog_name(&format!("{stem}.md"));
    }
    (ext.eq_ignore_ascii_case("md") || ext.eq_ignore_ascii_case("markdown"))
        && !super::changelog::is_changelog_name(name)
}

/// Is `path` an MDX file, which [`merge_mdx_with`] merges?
pub fn is_mdx_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("mdx"))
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
    merge_flavor(base, ours, theirs, diff_algorithm, false)
}

/// [`merge_with`] for MDX, with the extra conflicts the module docs list.
pub fn merge_mdx_with(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    merge_flavor(base, ours, theirs, diff_algorithm, true)
}

fn merge_flavor(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
    mdx: bool,
) -> Structured {
    let opts = &line::MergeOptions {
        diff_algorithm,
        ..line::MergeOptions::default()
    };
    let labels = Labels::default();
    if line::merge_lines_with_options(base, ours, theirs, &labels, opts).is_clean() {
        return Structured::Unsupported;
    }
    let merged = match merge_sections(base, ours, theirs, opts, mdx) {
        Ok(Structured::Clean(text)) => return Structured::Clean(text),
        Ok(s) => s,
        Err(Unsupported) => Structured::Unsupported,
    };
    for (small, large) in [(ours, theirs), (theirs, ours)] {
        if holds_heading_levels(base, small, large, mdx) {
            return Structured::Clean(large.to_owned());
        }
    }
    merged
}

/// Is `large` the merge as it stands: did `small` only change the level of
/// some headings, and does `large` make every one of those changes too? Any
/// doubt is a no.
fn holds_heading_levels(base: &str, small: &str, large: &str, mdx: bool) -> bool {
    // Always Myers, whatever the caller's diff: next to a rewritten section
    // the histogram diff can pair blank lines so that the changed heading is
    // no longer a replacement of the old one.
    let hunks = |side| line::diff_ranges(base, side, line::DiffAlgorithm::Myers);
    let small_hunks = hunks(small);
    if small_hunks.is_empty()
        || small_hunks
            .iter()
            .any(|(b, s)| (b.len(), s.len()) != (1, 1))
    {
        return false;
    }
    let large_hunks = hunks(large);
    let (Ok(bs), Ok(ss), Ok(ls)) = (parse(base), parse(small), parse(large)) else {
        return false;
    };
    let headings = [&bs, &ss, &ls].map(|s| heading_lines(s));
    let lines = [base, small, large].map(|t| t.split_inclusive('\n').collect::<Vec<_>>());
    let counts = lines.each_ref().map(|lines| {
        let mut counts: HashMap<&str, usize> = HashMap::with_capacity(lines.len());
        for l in lines {
            *counts.entry(l.trim()).or_default() += 1;
        }
        counts
    });
    let count = |line: &str| {
        counts
            .each_ref()
            .map(|c| c.get(line.trim()).copied().unwrap_or(0))
    };
    let held = |b_at: usize, s_at: usize| -> Option<bool> {
        let (old, new) = (*lines[0].get(b_at)?, *lines[1].get(s_at)?);
        let (old_level, old_title) = heading(old.trim_end_matches(['\n', '\r']))?;
        let (new_level, new_title) = heading(new.trim_end_matches(['\n', '\r']))?;
        let (_, range) = large_hunks.iter().find(|(b, _)| *b == (b_at..b_at + 1))?;
        let added = lines[2].get(range.clone())?;
        let at = added.iter().position(|l| *l == new)?;
        let (pre, post) = (added.get(..at)?, added.get(at + 1..)?);
        // Right below an HTML block without a blank line, it is no heading.
        let starts_block = pre.last().map_or(true, |l| l.trim().is_empty());
        // A new heading here would take over the old body.
        let takes_body = post.iter().any(|l| {
            let t = l.trim();
            heading(l.trim_end_matches(['\n', '\r'])).is_some()
                || (!t.is_empty() && (t.bytes().all(|b| b == b'=') || t.bytes().all(|b| b == b'-')))
        });
        Some(
            headings[0].contains(&b_at)
                && headings[1].contains(&s_at)
                && headings[2].contains(&(range.start + at))
                && old_title == new_title
                && old_level != new_level
                && starts_block
                && !takes_body
                // Nothing left open around the heading, in Markdown too.
                && mdx_facts(&pre.concat()).is_some()
                && mdx_facts(&post.concat()).is_some()
                // Not repeated, moved or restored anywhere.
                && count(old) == [1, 0, 0]
                && count(new) == [0, 1, 1],
        )
    };
    if !small_hunks
        .iter()
        .all(|(b, s)| held(b.start, s.start) == Some(true))
    {
        return false;
    }
    if large.matches("<!--").count() > base.matches("<!--").count() {
        return false;
    }
    if !mdx {
        return true;
    }
    match (all_mdx_facts(&bs), all_mdx_facts(&ss), all_mdx_facts(&ls)) {
        (Ok(b), Ok(s), Ok(l)) => !esm_clash(&[b, s, l]),
        _ => false,
    }
}

/// The index of each line that is a heading: where a section starts. A `#`
/// line in a fence, a comment or the front matter is none.
fn heading_lines(sections: &[Section<'_>]) -> HashSet<usize> {
    let mut at = 0;
    let mut found = HashSet::with_capacity(sections.len());
    for s in sections {
        if s.key != PREAMBLE && s.key != FRONT_MATTER {
            found.insert(at);
        }
        at += s.text.split_inclusive('\n').count();
    }
    found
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
    let mut opaque = Opaque::default();
    for l in lines {
        let line_start = pos;
        pos += l.len();
        let t = l.trim_end_matches(['\n', '\r']);
        if opaque.covers(t) {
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

/// Tracks the fenced code blocks and HTML comments of a text read line by
/// line: nothing inside one is a heading, a table or a list.
#[derive(Default)]
struct Opaque {
    fence: Option<(u8, usize)>,
    in_comment: bool,
}

impl Opaque {
    /// Is `line` (the next one, without its line ending) part of a fenced
    /// block or a multi-line comment, its first and last lines included?
    fn covers(&mut self, line: &str) -> bool {
        if let Some((ch, len)) = self.fence {
            if closes_fence(line, ch, len) {
                self.fence = None;
            }
            return true;
        }
        if self.in_comment {
            self.in_comment = !line.contains("-->");
            return true;
        }
        self.fence = opens_fence(line);
        let s = line.trim_start_matches(' ');
        self.in_comment = self.fence.is_none()
            && line.len() - s.len() <= 3
            && s.strip_prefix("<!--").is_some_and(|c| !c.contains("-->"));
        self.fence.is_some() || self.in_comment
    }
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
    mdx: bool,
) -> Result<Structured, Unsupported> {
    let (b, o, t) = (parse(base)?, parse(ours)?, parse(theirs)?);
    let facts = if mdx {
        match (all_mdx_facts(&b), all_mdx_facts(&o), all_mdx_facts(&t)) {
            (Ok(b), Ok(o), Ok(t)) => Some([b, o, t]),
            (Err(key), ..) | (_, Err(key), _) | (.., Err(key)) => return Ok(clash(key)),
        }
    } else {
        None
    };
    if facts.as_ref().is_some_and(esm_clash) {
        return Ok(Structured::Conflict(None));
    }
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
    // The last section whose tables and lists were merged by row and item.
    let mut by_block = None;
    // The sections both sides changed: base, ours, theirs and merged.
    let mut changed = Vec::new();
    ins.write(&mut out, 0)?;
    for (g, bs) in b.iter().enumerate() {
        let key = bs.key.as_str();
        match (orev[g], trev[g]) {
            (Some(i), Some(j)) => {
                if let Some([bf, of, tf]) = &facts {
                    // A section added below it can bring just a blank line.
                    let [bt, ot, tt] = [bs.text, o[i].text, t[j].text].map(str::trim_end);
                    let both = ot != bt && tt != bt && ot != tt;
                    if both && (bf[g].has_code() || of[i].has_code() || tf[j].has_code()) {
                        return Ok(clash(key));
                    }
                }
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
                    match merge_blocks(bs.text, o[i].text, t[j].text, opts) {
                        Some(text) => {
                            by_block = Some(key);
                            text
                        }
                        None => return Ok(clash(key)),
                    }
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
                let sides = [bs.text, o[i].text, t[j].text];
                if key != FRONT_MATTER && sides[1] != sides[0] && sides[2] != sides[0] {
                    changed.push((key, sides, text));
                }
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
    if let Some(key) = by_block {
        if check_bullets(base, ours, theirs, &out.text).is_err()
            || !nothing_came_back(base, ours, theirs, &out.text)
        {
            return Ok(clash(key));
        }
        // Once a part is merged by row, the file is no longer git's own merge,
        // so the parts that the line merge handled must hold up too.
        for (key, [b, o, t], merged) in &changed {
            if added_twice([b, o, t, merged]) || text_moved([b, o, t, merged]) {
                return Ok(clash(key));
            }
        }
    }
    if mdx {
        if let Err(key) = all_mdx_facts(&check) {
            return Ok(clash(key));
        }
    }
    Ok(Structured::Clean(out.text))
}

/// What the MDX rules need to know about a section that stands on its own.
#[derive(Default)]
struct MdxFacts<'a> {
    /// It has an `{expression}`, or a JSX tag written over several lines.
    code: bool,
    /// Its `import` and `export` blocks.
    esm: Vec<&'a str>,
}

impl MdxFacts<'_> {
    fn has_code(&self) -> bool {
        self.code || !self.esm.is_empty()
    }
}

/// [`mdx_facts`] of each section (nothing for front matter, which is YAML), or
/// the key of the first one that doesn't stand on its own.
fn all_mdx_facts<'a, 's>(sections: &'s [Section<'a>]) -> Result<Vec<MdxFacts<'a>>, &'s str> {
    sections
        .iter()
        .map(|s| match s.key.as_str() {
            FRONT_MATTER => Ok(MdxFacts::default()),
            key => mdx_facts(s.text).ok_or(key),
        })
        .collect()
}

/// Did a side remove or edit an `import`/`export` block, or did both add one?
fn esm_clash([b, o, t]: &[Vec<MdxFacts<'_>>; 3]) -> bool {
    /// How many blocks `side` adds, or `None` if one of base's is gone.
    fn added(base: &[MdxFacts<'_>], side: &[MdxFacts<'_>]) -> Option<usize> {
        let mut left: HashMap<&str, usize> = HashMap::new();
        for block in side.iter().flat_map(|f| &f.esm) {
            *left.entry(block).or_default() += 1;
        }
        for block in base.iter().flat_map(|f| &f.esm) {
            let n = left.get_mut(block).filter(|n| **n > 0)?;
            *n -= 1;
        }
        Some(left.values().sum())
    }
    match (added(b, o), added(b, t)) {
        (Some(o), Some(t)) => o > 0 && t > 0,
        _ => true,
    }
}

/// Scan one section of an MDX file. `None` when it doesn't stand on its own:
/// something in it is still open at its end or closes what it didn't open, or
/// the scan can't tell.
fn mdx_facts(text: &str) -> Option<MdxFacts<'_>> {
    let mut facts = MdxFacts::default();
    // The JSX tags still open.
    let mut open: Vec<&str> = Vec::new();
    let mut rest = text;
    let mut line_start = true;
    // Can an `import`/`export` block start on this line?
    let mut block_start = true;
    while !rest.is_empty() {
        if std::mem::take(&mut line_start) {
            let line = rest.lines().next().unwrap_or_default();
            if let Some(len) = mdx_fence(rest, line)? {
                rest = &rest[len..];
                (line_start, block_start) = (true, true);
                continue;
            }
            if starts_esm(line) {
                let len = rest
                    .split_inclusive('\n')
                    .take_while(|l| !l.trim().is_empty())
                    .map(str::len)
                    .sum();
                let block = &rest[..len];
                if !balanced(block) {
                    return None;
                }
                facts.esm.push(block.trim_end());
                // In a paragraph it may be prose, so scan it as that too.
                if block_start {
                    rest = &rest[len..];
                    line_start = true;
                    continue;
                }
            }
            block_start = line.trim().is_empty() || heading(line).is_some();
        }
        let Some(at) = rest.find(['\n', '\\', '`', '{', '}', '<']) else {
            break;
        };
        rest = &rest[at..];
        let len = match rest.as_bytes()[0] {
            b'\n' => {
                line_start = true;
                1
            }
            b'\\' if rest[1..].starts_with(|c: char| c.is_ascii_punctuation()) => 2,
            b'\\' => 1,
            b'`' => code_span(rest)?,
            b'{' => {
                facts.code = true;
                expression(rest)?
            }
            b'<' if rest[1..].starts_with(char::is_whitespace) => 1,
            b'<' => {
                let tag = jsx_tag(rest)?;
                facts.code |= tag.code;
                match tag.kind {
                    TagKind::Open => open.push(tag.name),
                    TagKind::Close if open.pop() != Some(tag.name) => return None,
                    TagKind::Close | TagKind::Empty => {}
                }
                tag.len
            }
            // A `}` that closes nothing.
            _ => return None,
        };
        rest = &rest[len..];
    }
    open.is_empty().then_some(facts)
}

/// The length of the fenced code block that `text` starts with (`line` is its
/// first line), if it does; `None` when the fence is never closed. MDX has no
/// indented code, so a fence may be indented by any amount, and it may start
/// in a block quote or a list item.
fn mdx_fence(text: &str, line: &str) -> Option<Option<usize>> {
    let mut s = line.trim_start();
    let mut quoted = false;
    loop {
        let inner = if let Some(inner) = s.strip_prefix('>') {
            quoted = true;
            inner
        } else {
            let marker = s.trim_start_matches(|c: char| c.is_ascii_digit());
            let after = if marker.len() < s.len() {
                marker.strip_prefix(['.', ')'])
            } else {
                s.strip_prefix(['-', '*', '+'])
            };
            match after.filter(|a| a.starts_with([' ', '\t'])) {
                Some(after) => after,
                None => break,
            }
        };
        s = inner.trim_start();
    }
    let Some((ch, len)) = opens_fence(s) else {
        return Some(None);
    };
    let mut end = 0;
    for (i, l) in text.split_inclusive('\n').enumerate() {
        end += l.len();
        let l = if quoted {
            l.trim_start_matches(|c: char| c == '>' || c.is_whitespace())
        } else {
            l.trim_start()
        };
        if i > 0 && closes_fence(l, ch, len) {
            return Some(Some(end));
        }
    }
    None
}

/// Could an `import` or `export` block start with `line`?
fn starts_esm(line: &str) -> bool {
    ["import", "export"].iter().any(|word| {
        line.strip_prefix(word).is_some_and(|after| {
            after.is_empty()
                || after.starts_with(|c: char| c.is_whitespace() || "{*'\"".contains(c))
        })
    })
}

/// Does `code` close every bracket, comment and template literal it opens?
/// Strings are not read, so one with a bracket in it can make this false.
fn balanced(code: &str) -> bool {
    let (mut braces, mut parens, mut brackets, mut ticks) = (0i64, 0i64, 0i64, 0usize);
    for b in code.bytes() {
        match b {
            b'{' => braces += 1,
            b'}' => braces -= 1,
            b'(' => parens += 1,
            b')' => parens -= 1,
            b'[' => brackets += 1,
            b']' => brackets -= 1,
            b'`' => ticks += 1,
            _ => continue,
        }
        if braces < 0 || parens < 0 || brackets < 0 {
            return false;
        }
    }
    (braces, parens, brackets, ticks % 2) == (0, 0, 0, 0)
        && code.matches("/*").count() == code.matches("*/").count()
}

/// The length of the `{expression}` that `text` starts with. Tags in it are
/// not looked at.
fn expression(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    for (i, b) in text.bytes().enumerate() {
        match b {
            b'{' => depth += 1,
            b'}' if depth == 1 => return balanced(&text[..=i]).then_some(i + 1),
            b'}' => depth -= 1,
            _ => {}
        }
    }
    None
}

/// The length of the code span that `text` starts with, or of its backticks
/// alone when no run as long closes it in the paragraph. `None` for a span over
/// several lines that hides markup: the lines may not be one paragraph.
fn code_span(text: &str) -> Option<usize> {
    let body = text.trim_start_matches('`');
    let ticks = text.len() - body.len();
    let mut pos = ticks;
    for (i, line) in body.split_inclusive('\n').enumerate() {
        if i > 0 && line.trim().is_empty() {
            break;
        }
        let mut rest = line;
        while let Some(at) = rest.find('`') {
            let after = rest[at..].trim_start_matches('`');
            let run = rest.len() - at - after.len();
            if run == ticks {
                let end = pos + (line.len() - after.len());
                let hidden = &text[ticks..end - ticks];
                let markup = hidden.contains(['<', '{', '}'])
                    || hidden.contains("```")
                    || hidden.contains("~~~");
                return (i == 0 || !markup).then_some(end);
            }
            rest = after;
        }
        pos += line.len();
    }
    Some(ticks)
}

enum TagKind {
    Open,
    Close,
    /// `<Name />`
    Empty,
}

struct Tag<'a> {
    kind: TagKind,
    /// Empty for a fragment (`<>`).
    name: &'a str,
    len: usize,
    /// It has an `{expression}` or a line break in it.
    code: bool,
}

/// The JSX tag that `text` starts with. `None` when it isn't finished or isn't
/// one (`<!-- -->`, `<https://...>`, `<3`).
fn jsx_tag(text: &str) -> Option<Tag<'_>> {
    let in_name = |c: char| c.is_alphanumeric() || "_$-.:".contains(c);
    let inner = text.strip_prefix('<')?;
    let (inner, closes) = match inner.strip_prefix('/') {
        Some(inner) => (inner, true),
        None => (inner, false),
    };
    let mut rest = inner.trim_start_matches(in_name);
    let name = &inner[..inner.len() - rest.len()];
    if name.starts_with(|c: char| c.is_numeric() || "-.:".contains(c))
        || (name.is_empty() && !rest.starts_with('>'))
    {
        return None;
    }
    let mut has_expression = false;
    let kind = loop {
        let c = rest.chars().next()?;
        let after = &rest[c.len_utf8()..];
        rest = match c {
            '>' if closes => break TagKind::Close,
            '>' => break TagKind::Open,
            c if c.is_whitespace() => after,
            _ if closes => return None,
            '/' if after.starts_with('>') => {
                rest = after;
                break TagKind::Empty;
            }
            '"' | '\'' => after.split_once(c)?.1,
            '{' => {
                has_expression = true;
                let after = &rest[expression(rest)?..];
                // `{"}"}` ends later than `expression` says.
                if !after.starts_with(|c: char| c.is_whitespace() || "/>{".contains(c)) {
                    return None;
                }
                after
            }
            c if in_name(c) || c == '=' => after,
            _ => return None,
        };
    };
    let len = text.len() - rest.len() + 1;
    Some(Tag {
        kind,
        name,
        len,
        code: has_expression || text[..len].contains('\n'),
    })
}

/// A table row or a list item.
struct Item<'a> {
    /// What it is matched by: a row's first cell, an item's whole text.
    key: String,
    /// What is compared: a row's cells without padding, an item's lines.
    value: Vec<&'a str>,
    /// Its lines as written.
    raw: &'a str,
}

/// The rows of a table, or the items of a list.
struct Items<'a> {
    raw: &'a str,
    items: Vec<Item<'a>>,
}

/// A table whose every line starts and ends with a `|`.
struct Table<'a> {
    header: Vec<&'a str>,
    /// Per column: a colon on the left, on the right.
    align: Vec<(bool, bool)>,
    /// The header line and the delimiter line as written.
    head: [&'a str; 2],
    rows: Items<'a>,
}

/// The line ending all of `text` uses (is it CRLF?), if it uses just one.
fn crlf(text: &str) -> Option<bool> {
    let count = |p: &str| text.matches(p).count();
    let (lf, crlf, cr) = (count("\n"), count("\r\n"), count("\r"));
    (cr == crlf && (crlf == 0 || crlf == lf)).then_some(crlf > 0)
}

/// The trimmed cells of a table line. `None` when it doesn't start and end
/// with a `|`, is indented like code, has no line ending, or has a `|` after
/// two backslashes (renderers disagree on whether that one is escaped).
fn cells(line: &str) -> Option<Vec<&str>> {
    let t = line.strip_suffix('\n')?.trim_end_matches([' ', '\t', '\r']);
    let s = t.trim_start_matches(' ');
    let inner = s.strip_prefix('|')?.strip_suffix('|')?;
    if t.len() - s.len() > 3 || inner.ends_with('\\') || inner.contains("\\\\|") {
        return None;
    }
    let mut cells = Vec::new();
    let mut start = 0;
    for (i, _) in inner.match_indices('|') {
        if !inner[..i].ends_with('\\') {
            cells.push(inner[start..i].trim_matches([' ', '\t']));
            start = i + 1;
        }
    }
    cells.push(inner[start..].trim_matches([' ', '\t']));
    Some(cells)
}

/// The alignment of each column, if `cells` are those of a delimiter row
/// (`| --- | :-: |`).
fn alignment(cells: &[&str]) -> Option<Vec<(bool, bool)>> {
    cells
        .iter()
        .map(|c| {
            let dashes = c.strip_prefix(':').unwrap_or(c);
            let dashes = dashes.strip_suffix(':').unwrap_or(dashes);
            (!dashes.is_empty() && dashes.bytes().all(|b| b == b'-'))
                .then(|| (c.starts_with(':'), c.ends_with(':')))
        })
        .collect()
}

/// A first cell as a key: lowercase, without emphasis, code marks, escapes,
/// footnotes and link targets, so that two spellings of one name are one row.
/// Too coarse is safe (a repeated key is a conflict), too fine is not. What it
/// can't reduce is [`unreadable`].
fn row_key(cell: &str) -> String {
    let digit = |c: Option<char>| c.is_some_and(|c| c.is_ascii_digit());
    let mut key = String::with_capacity(cell.len());
    let mut chars = cell.chars();
    while let Some(c) = chars.next() {
        let rest = chars.as_str();
        let skipped = match c {
            ']' if rest.starts_with('(') => link_end(rest),
            ']' if rest.starts_with('[') => rest.split_once(']').map(|(_, after)| after),
            '[' if rest.starts_with('^') => rest.split_once(']').map(|(_, after)| after),
            _ => None,
        };
        if let Some(after) = skipped {
            chars = after.chars();
            continue;
        }
        match c {
            '[' | ']' | '`' | '\\' => {}
            // `1.4_1` is not `1.41`.
            '*' | '_' | '~'
                if !(digit(key.chars().next_back())
                    && digit(
                        rest.trim_start_matches(['*', '_', '~', '\\'])
                            .chars()
                            .next(),
                    )) => {}
            c => key.extend(c.to_lowercase()),
        }
    }
    key.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// What follows a link target in parentheses, which may hold balanced ones.
fn link_end(target: &str) -> Option<&str> {
    let (mut depth, mut escaped) = (0usize, false);
    for (i, c) in target.char_indices() {
        match c {
            _ if escaped => {}
            '(' => depth += 1,
            ')' if depth == 1 => return Some(&target[i + 1..]),
            ')' => depth = depth.saturating_sub(1),
            _ => {}
        }
        escaped = c == '\\' && !escaped;
    }
    None
}

/// Does a first cell have markup that [`row_key`] leaves in: HTML, a character
/// reference, an image, or a link target with quotes? Another spelling of the
/// same name could then go unnoticed.
fn unreadable(cell: &str) -> bool {
    let html = |text: &str| {
        text.match_indices('<').any(|(i, _)| {
            text[i + 1..].starts_with(|c: char| c.is_ascii_alphabetic() || "/!?".contains(c))
        })
    };
    // Every other part is code, unless a backtick is escaped.
    cell.contains("\\`")
        || cell.split('`').step_by(2).any(html)
        || cell
            .split_once('&')
            .is_some_and(|(_, rest)| rest.contains(';'))
        || cell.contains("![")
        || cell
            .split_once("](")
            .is_some_and(|(_, target)| target.contains(['"', '\'', '<']))
}

/// Split a section into its tables and the text around them: always one more
/// text (maybe empty) than tables. `None` if a table has a line this merge
/// can't read, or text right below it.
fn split_tables(text: &str) -> Option<(Vec<&str>, Vec<Table<'_>>)> {
    let (mut texts, mut tables) = (Vec::new(), Vec::new());
    let mut opaque = Opaque::default();
    let mut lines = text.split_inclusive('\n').peekable();
    let (mut pos, mut text_start) = (0, 0);
    while let Some(line) = lines.next() {
        let start = pos;
        pos += line.len();
        if opaque.covers(line.trim_end_matches(['\n', '\r'])) {
            continue;
        }
        let Some(header) = cells(line) else {
            continue;
        };
        let Some((delimiter, align)) = lines
            .peek()
            .and_then(|l| Some((*l, alignment(&cells(l)?)?)))
        else {
            continue;
        };
        if align.len() != header.len() {
            continue;
        }
        lines.next();
        pos += delimiter.len();
        let rows_start = pos;
        let mut items = Vec::new();
        while let Some(raw) = lines.next_if(|l| !l.trim().is_empty()) {
            let value = cells(raw).filter(|c| c.len() == header.len())?;
            pos += raw.len();
            items.push(Item {
                key: row_key(value.first()?),
                value,
                raw,
            });
        }
        texts.push(&text[text_start..start]);
        text_start = pos;
        tables.push(Table {
            header,
            align,
            head: [line, delimiter],
            rows: Items {
                raw: &text[rows_start..pos],
                items,
            },
        });
    }
    texts.push(&text[text_start..]);
    Some((texts, tables))
}

/// Merge a section the line merge conflicts in: its tables row by row, the
/// text around them line by line or, failing that, its lists item by item.
/// `None` (a conflict) whenever the versions don't line up.
fn merge_blocks(base: &str, ours: &str, theirs: &str, opts: &line::MergeOptions) -> Option<String> {
    let eol = crlf(base)?;
    if crlf(ours)? != eol || crlf(theirs)? != eol {
        return None;
    }
    let (bx, b) = split_tables(base)?;
    let (ox, o) = split_tables(ours)?;
    let (tx, t) = split_tables(theirs)?;
    if o.len() != b.len() || t.len() != b.len() {
        return None;
    }
    let mut out = String::with_capacity(ours.len().max(theirs.len()) + theirs.len() / 4);
    out.push_str(&merge_text(base, bx[0], ox[0], tx[0], opts)?);
    for (k, (bt, (ot, tt))) in b.iter().zip(o.iter().zip(&t)).enumerate() {
        // Two tables with one header can't be told apart when one goes.
        if [ot, tt]
            .iter()
            .any(|s| s.header != bt.header || s.align != bt.align)
            || b[..k].iter().any(|other| other.header == bt.header)
        {
            return None;
        }
        for ((bl, ol), tl) in bt.head.iter().zip(ot.head).zip(tt.head) {
            out.push_str(if ol == *bl { tl } else { ol });
        }
        out.push_str(&merge_rows(bt, ot, tt)?);
        out.push_str(&merge_text(base, bx[k + 1], ox[k + 1], tx[k + 1], opts)?);
    }
    check_bullets(base, ours, theirs, &out).ok()?;
    check_rows([&b, &o, &t], &split_tables(&out)?.1)?;
    Some(out)
}

/// Every row must be in the merged section as often as a 3-way merge of its
/// count says. Tables are merged one at a time, so this is what catches a row
/// that one side moved to another table and the other side deleted.
fn check_rows(versions: [&[Table<'_>]; 3], merged: &[Table<'_>]) -> Option<()> {
    if merged.len() != versions[0].len() {
        return None;
    }
    let mut counts = HashMap::<&[&str], [usize; 4]>::new();
    for (i, tables) in versions.into_iter().chain([merged]).enumerate() {
        for row in tables.iter().flat_map(|t| &t.rows.items) {
            counts.entry(&row.value).or_default()[i] += 1;
        }
    }
    counts
        .into_values()
        .all(|[b, o, t, m]| {
            if o == b {
                m == t
            } else {
                (t == b || t == o) && m == o
            }
        })
        .then_some(())
}

/// Does the merged file have nothing more often than both sides' changes add up
/// to? Parts are merged one at a time, so this is what catches a row, an item or
/// a line of text that one side moved to another part or section and the other
/// side deleted, or moved elsewhere. Rows and items go by [`entry_name`], so one
/// edited on the way, or moved from a table to a list, is still found; every
/// line goes by its text and by its [`spelling`].
fn nothing_came_back(base: &str, ours: &str, theirs: &str, merged: &str) -> bool {
    // The first part of a key keeps the three kinds of names apart.
    let mut counts = HashMap::<(u8, String), [usize; 4]>::new();
    for (i, text) in [base, ours, theirs, merged].into_iter().enumerate() {
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            if line.trim().is_empty() || is_delimiter(line) {
                continue;
            }
            // The line above a delimiter is a table's header, not a row.
            let header = lines.peek().is_some_and(|l| is_delimiter(l));
            let names = [
                entry_name(line).filter(|_| !header),
                Some(line.trim().to_owned()),
                Some(spelling(line)).filter(|s| !s.is_empty()),
            ];
            for (kind, name) in (0..).zip(names) {
                if let Some(name) = name {
                    counts.entry((kind, name)).or_default()[i] += 1;
                }
            }
        }
    }
    counts
        .into_values()
        .all(|[b, o, t, m]| m == 0 || m + b <= o + t)
}

/// A line as [`row_key`] reads it, without quote marks and list markers, so that
/// text put in bold, quoted or made a list item on the way is still found.
fn spelling(line: &str) -> String {
    let text = line.trim_start_matches([' ', '\t', '>']);
    match entry(text) {
        Some((true, item)) => row_key(item_text(item)),
        _ => row_key(text),
    }
}

/// Did the sides of a section move one text in ways that leave both copies, or
/// bring it back? Looks at the lines that are no row, item or table header:
///
/// - both sides took a line away and one of them added another line: that may be
///   the same text, moved and edited, which the other side deleted;
/// - both sides added a line and the merge has both copies.
fn text_moved(versions: [&str; 4]) -> bool {
    let mut counts = HashMap::<&str, [usize; 4]>::new();
    for (i, text) in versions.into_iter().enumerate() {
        let mut lines = text.lines().peekable();
        while let Some(line) = lines.next() {
            let header = lines.peek().is_some_and(|l| is_delimiter(l));
            if !(header || line.trim().is_empty() || is_delimiter(line))
                && entry_name(line).is_none()
            {
                counts.entry(line.trim()).or_default()[i] += 1;
            }
        }
    }
    let (mut gone, mut new) = (false, false);
    for (line, [b, o, t, m]) in counts {
        gone |= o < b && t < b;
        new |= o != t && o.max(t) > b;
        // Fences and rules are often there twice.
        if o > b && t > b && m > o.max(t) && line.contains(char::is_alphanumeric) {
            return true;
        }
    }
    gone && new
}

/// Is `line` the delimiter row of a table, with or without outer pipes?
fn is_delimiter(line: &str) -> bool {
    line.contains('|') && line.contains('-') && line.trim().bytes().all(|b| b"|-: \t".contains(&b))
}

/// The text of a list item from its marker's last character on (`true`), or the
/// first cell of a table row (`false`). `None` for any other line.
fn entry(line: &str) -> Option<(bool, &str)> {
    let line = line.trim();
    if bullet(line).is_some() {
        return Some((true, line));
    }
    let number = line.trim_start_matches(|c: char| c.is_ascii_digit());
    if number.len() < line.len() && (number.starts_with(". ") || number.starts_with(") ")) {
        return Some((true, number));
    }
    let row = line.strip_prefix('|').unwrap_or(line);
    let (end, _) = row
        .match_indices('|')
        .find(|(i, _)| !row[..*i].ends_with('\\'))?;
    Some((false, &row[..end]))
}

/// What a table row or list item is about, however its table or list is written:
/// the first cell, or what the item starts with (its whole first line if nothing
/// marks that). `None` for any other line.
fn entry_name(line: &str) -> Option<String> {
    let (item, text) = entry(line)?;
    let name = if item {
        lead(text).unwrap_or_else(|| row_key(item_text(text)))
    } else {
        row_key(text)
    };
    (!name.is_empty()).then_some(name)
}

/// Did both sides add a row or item with one name to a section, and does its
/// merge have both? Its tables and lists are read as one, since a table or list
/// can't be told from the next one for sure. Also `true` when both sides added
/// something and one of the new names is [`unreadable`].
fn added_twice(versions: [&str; 4]) -> bool {
    // Per name: how often each version has it, and whether it can be read.
    let mut counts = HashMap::<String, ([usize; 4], bool)>::new();
    for (i, text) in versions.into_iter().enumerate() {
        for (names, hidden) in entries(text) {
            for name in names {
                let count = counts.entry(name).or_default();
                count.0[i] += 1;
                count.1 |= hidden;
            }
        }
    }
    let (mut ours, mut theirs, mut unread) = (false, false, false);
    for ([b, o, t, m], hidden) in counts.into_values() {
        match (o > b, t > b) {
            // The same addition on both sides is written once.
            (true, true) if m > o.max(t) => return true,
            (true, false) => ours = true,
            (false, true) => theirs = true,
            _ => continue,
        }
        unread |= hidden;
    }
    ours && theirs && unread
}

/// Every table row and list item of a section, nested, numbered and quoted ones
/// included: its names, as [`merge_rows`] and [`merge_list`] compare them, and
/// whether they are [`unreadable`].
fn entries(section: &str) -> Vec<(HashSet<String>, bool)> {
    // Per entry: is it an item, its first line and all its lines.
    let mut found: Vec<(bool, &str, String)> = Vec::new();
    let mut opaque = Opaque::default();
    // Is the next line a wrapped line of the last item, if it is no entry?
    let mut open = false;
    fn unquoted(l: &str) -> &str {
        l.trim_start_matches([' ', '\t', '>'])
    }
    let mut lines = section.lines().peekable();
    while let Some(line) = lines.next() {
        if opaque.covers(line) {
            open = false;
            continue;
        }
        let text = unquoted(line);
        if lines.next_if(|l| is_delimiter(unquoted(l))).is_some() {
            // A table's header.
            open = false;
        } else if let Some((item, first)) = entry(text) {
            found.push((item, first, first.to_owned()));
            open = item;
        } else if text.trim().is_empty() {
            open = false;
        } else if let Some((_, _, whole)) = found.last_mut().filter(|_| open) {
            whole.push(' ');
            whole.push_str(text.trim());
        }
    }
    let names = |(item, first, whole): (bool, &str, String)| {
        if !item {
            let key = trim_name(&row_key(first));
            // `1.5` and `v1.5.0` are one version.
            let key = version(&key).map_or(key, |v| format!("{v:?}"));
            return (HashSet::from([key]), unreadable(first));
        }
        let names = [first, &whole]
            .into_iter()
            .flat_map(|text| [lead(text), Some(row_key(item_text(text)))])
            .flatten()
            .map(|name| trim_name(&name))
            .collect();
        (names, unreadable(item_text(&whole)))
    };
    found.into_iter().map(names).collect()
}

/// A name without the punctuation it may end with.
fn trim_name(name: &str) -> String {
    name.trim_end_matches([':', '.', ' ']).to_owned()
}

/// The base items `s..e` that a side replaced with its items `new`; nothing
/// is removed when `s == e`.
#[derive(Clone)]
struct Hunk {
    s: usize,
    e: usize,
    new: std::ops::Range<usize>,
}

impl Hunk {
    fn inserts(&self) -> bool {
        self.s == self.e
    }
}

/// How two sides changed the same rows or items. Neither overlaps the other.
struct Changes<'i, 'a> {
    b: &'i [Item<'a>],
    o: &'i [Item<'a>],
    t: &'i [Item<'a>],
    /// For each base item, where each side has it.
    kept: [Vec<Option<usize>>; 2],
    /// What both sides did alike.
    both: Vec<Hunk>,
    /// What only ours, and only theirs, did.
    ours: Vec<Hunk>,
    theirs: Vec<Hunk>,
}

/// Where `side` has each base item, and its hunks. `None` for a repeated or
/// empty key, or base items in another order.
fn diff_items(b: &[Item<'_>], side: &[Item<'_>]) -> Option<(Vec<Option<usize>>, Vec<Hunk>)> {
    let mut at = HashMap::with_capacity(side.len());
    for (i, item) in side.iter().enumerate() {
        if item.key.is_empty() || at.insert(item.key.as_str(), i).is_some() {
            return None;
        }
    }
    let kept: Vec<_> = b.iter().map(|i| at.get(i.key.as_str()).copied()).collect();
    let mut hunks = Vec::new();
    let (mut s, mut from) = (0, 0);
    let ends = kept
        .iter()
        .enumerate()
        .filter_map(|(g, i)| Some((g, (*i)?)));
    for (e, to) in ends.chain([(b.len(), side.len())]) {
        if to < from {
            return None;
        }
        if s < e || from < to {
            hunks.push(Hunk {
                s,
                e,
                new: from..to,
            });
        }
        (s, from) = (e + 1, to + 1);
    }
    Some((kept, hunks))
}

impl<'i, 'a> Changes<'i, 'a> {
    /// `None` when the sides changed the same place, or added the same key,
    /// in different ways, or when a side kept none of the base items.
    fn new(b: &'i [Item<'a>], o: &'i [Item<'a>], t: &'i [Item<'a>]) -> Option<Self> {
        diff_items(b, b)?;
        let (okept, ohunks) = diff_items(b, o)?;
        let (tkept, mut theirs) = diff_items(b, t)?;
        // A side that kept nothing may have another list or table here.
        let gone = |kept: &[Option<usize>]| kept.iter().all(Option::is_none);
        if !b.is_empty() && (gone(&okept) || gone(&tkept)) {
            return None;
        }
        let (mut both, mut ours) = (Vec::new(), Vec::new());
        for h in ohunks {
            let same = |x: &Hunk| {
                (x.s, x.e, x.new.len()) == (h.s, h.e, h.new.len())
                    && o[h.new.clone()]
                        .iter()
                        .zip(&t[x.new.clone()])
                        .all(|(a, b)| a.value == b.value)
            };
            if let Some(k) = theirs.iter().position(same) {
                theirs.remove(k);
                both.push(h);
                continue;
            }
            // Hunks may touch; an insertion inside a removed run overlaps it.
            if theirs.iter().any(|x| x.s < h.e && h.s < x.e) {
                return None;
            }
            ours.push(h);
        }
        let c = Changes {
            b,
            o,
            t,
            kept: [okept, tkept],
            both,
            ours,
            theirs,
        };
        let new: HashSet<_> = (c.both.iter().chain(&c.ours))
            .flat_map(|h| &o[h.new.clone()])
            .map(|i| i.key.as_str())
            .collect();
        let (_, theirs) = c.added();
        (!theirs.iter().any(|i| new.contains(i.key.as_str()))).then_some(c)
    }

    /// The items only ours, and only theirs, added.
    fn added(&self) -> (Vec<&'i Item<'a>>, Vec<&'i Item<'a>>) {
        let of = |side: &'i [Item<'a>], hunks: &[Hunk]| {
            hunks
                .iter()
                .flat_map(|h| &side[h.new.clone()])
                .collect::<Vec<_>>()
        };
        (of(self.o, &self.ours), of(self.t, &self.theirs))
    }

    /// The merged lines. `None` when a side changed an item that the other
    /// changed differently or removed.
    fn write(&self, theirs_first: bool) -> Option<String> {
        let mut out = String::new();
        let ours = self.both.iter().chain(&self.ours).map(|h| (h, self.o));
        let theirs = self.theirs.iter().map(|h| (h, self.t));
        let mut hunks: Vec<_> = if theirs_first {
            theirs.chain(ours).collect()
        } else {
            ours.chain(theirs).collect()
        };
        // Stable: at a shared point the side that goes first stays first.
        hunks.sort_by_key(|(h, _)| (h.s, h.e));
        let mut hunks = hunks.into_iter().peekable();
        for g in 0..=self.b.len() {
            while let Some((h, side)) = hunks.next_if(|(h, _)| h.s == g) {
                out.extend(side[h.new.clone()].iter().map(|i| i.raw));
            }
            let Some(b) = self.b.get(g) else {
                break;
            };
            let [o, t] = [(&self.kept[0], self.o), (&self.kept[1], self.t)]
                .map(|(kept, side)| kept[g].map(|i| &side[i]));
            match (o, t) {
                (Some(o), Some(t)) => out.push_str(if o.value == t.value {
                    // Perhaps only the padding differs.
                    if o.raw == b.raw {
                        t.raw
                    } else {
                        o.raw
                    }
                } else if o.value == b.value {
                    t.raw
                } else if t.value == b.value {
                    o.raw
                } else {
                    return None;
                }),
                (Some(x), None) | (None, Some(x)) if x.value != b.value => return None,
                _ => {}
            }
        }
        Some(out)
    }
}

/// A version number as its parts: an optional `v`, then two or more numbers.
/// Trailing zeros are dropped, so `1.2` equals `1.2.0`. `None` for anything
/// else, pre-releases included: their order is not worth guessing.
fn version(key: &str) -> Option<Vec<u64>> {
    let parts = key.strip_prefix(['v', 'V']).unwrap_or(key).split('.');
    let mut parts = parts
        .map(|p| {
            let digits = p.bytes().all(|b| b.is_ascii_digit());
            digits.then(|| p.parse().ok()).flatten()
        })
        .collect::<Option<Vec<u64>>>()?;
    if parts.len() < 2 {
        return None;
    }
    while parts.last() == Some(&0) {
        parts.pop();
    }
    Some(parts)
}

/// Does `text` (a [`row_key`]) have a version number in it, even one that
/// [`version`] can't order: `1.5.0-rc.1`, `release-1.4.1`, `1.x`, `v2`, `beta 3`?
fn mentions_version(text: &str) -> bool {
    const KINDS: [&str; 9] = [
        "v", "version", "release", "rc", "alpha", "beta", "pre", "preview", "build",
    ];
    let dotted =
        |w: &[u8]| w[0].is_ascii_digit() && w[1] == b'.' && (w[2].is_ascii_digit() || w[2] == b'x');
    if text.as_bytes().windows(3).any(dotted) {
        return true;
    }
    let mut words = text.split(|c: char| !c.is_alphanumeric()).peekable();
    while let Some(word) = words.next() {
        let kind = word.trim_end_matches(|c: char| c.is_ascii_digit());
        let numbered = kind != word
            || words
                .peek()
                .is_some_and(|w| w.starts_with(|c: char| c.is_ascii_digit()));
        if numbered && KINDS.contains(&kind) {
            return true;
        }
    }
    false
}

/// Is a cell a version rather than prose that mentions one? It starts with a
/// version, or has one among at most three words.
fn is_version_cell(cell: &str) -> bool {
    let key = row_key(cell);
    let first = key.split(' ').next().unwrap_or_default();
    mentions_version(first) || (key.split(' ').count() <= 3 && mentions_version(&key))
}

/// Merge the rows of one table.
fn merge_rows(b: &Table<'_>, o: &Table<'_>, t: &Table<'_>) -> Option<String> {
    if o.rows.raw == b.rows.raw {
        return Some(t.rows.raw.to_owned());
    }
    if t.rows.raw == b.rows.raw {
        return Some(o.rows.raw.to_owned());
    }
    let c = Changes::new(&b.rows.items, &o.rows.items, &t.rows.items)?;
    let (on, tn) = c.added();
    if on.is_empty() || tn.is_empty() {
        return c.write(false);
    }
    // One name spelled in two ways would be two rows.
    if on.iter().chain(&tn).any(|i| unreadable(i.value[0])) {
        return None;
    }
    let name = |i: &&Item<'_>| i.key.trim_end_matches([':', ' ']).to_owned();
    let names: HashSet<_> = on.iter().map(name).collect();
    if tn.iter().any(|i| names.contains(&name(i))) {
        return None;
    }
    let named = |h: &str| {
        let name = row_key(h);
        name.contains("version") || name.contains("release")
    };
    let rows = || c.b.iter().chain(on.iter().chain(&tn).copied());
    let versions = named(b.header.first()?) || rows().any(|i| mentions_version(&i.key));
    if versions {
        check_versions(&c, &on, &tn)?;
    } else if b.header[1..].iter().any(|h| named(h))
        || rows().any(|i| i.value[1..].iter().any(|v| is_version_cell(v)))
    {
        // The versions are in another column: both sides may have added the
        // same one, and the first column doesn't say which goes on top.
        return None;
    }
    c.write(versions)
}

/// May the rows both sides added to a table of versions be kept as they are?
/// Only when theirs are all higher than ours, and highest first is how the
/// result reads where they meet. Otherwise a person has to renumber a row.
fn check_versions(c: &Changes<'_, '_>, ours: &[&Item<'_>], theirs: &[&Item<'_>]) -> Option<()> {
    let of =
        |items: &[&Item<'_>]| -> Option<Vec<_>> { items.iter().map(|i| version(&i.key)).collect() };
    // Highest first: theirs, then ours.
    let mut new = of(theirs)?;
    new.extend(of(ours)?);
    if !new.windows(2).all(|w| w[0] > w[1]) {
        return None;
    }
    let adds = |h: &&Hunk| !h.new.is_empty();
    for oh in c.ours.iter().filter(adds) {
        for th in c.theirs.iter().filter(adds) {
            if oh.inserts() && th.inserts() && oh.s == th.s {
                let above = oh.s.checked_sub(1).and_then(|i| c.b.get(i));
                if above.is_some_and(|i| version(&i.key).as_ref() <= new.first()) {
                    return None;
                }
                if let Some(below) = c.b.get(oh.s) {
                    if version(&below.key)? >= *new.last()? {
                        return None;
                    }
                }
            } else if th.e >= oh.s {
                // They only touch, or theirs is higher but further down.
                return None;
            }
        }
    }
    Some(())
}

/// Merge the text around tables line by line, or list item by list item when
/// that conflicts. `section` is the whole base section the text is from.
fn merge_text(
    section: &str,
    base: &str,
    ours: &str,
    theirs: &str,
    opts: &line::MergeOptions,
) -> Option<String> {
    let lines = |b: &str, o: &str, t: &str| {
        let m = line::merge_lines_with_options(b, o, t, &Labels::default(), opts);
        m.is_clean().then_some(m.text)
    };
    if let Some(text) = lines(base, ours, theirs) {
        return Some(text);
    }
    let (bx, b) = split_lists(base)?;
    let (ox, o) = split_lists(ours)?;
    let (tx, t) = split_lists(theirs)?;
    if o.len() != b.len() || t.len() != b.len() {
        return None;
    }
    same_lists(section, &b, [&o, &t])?;
    let mut out = lines(bx[0], ox[0], tx[0])?;
    for (k, (bl, (ol, tl))) in b.iter().zip(o.iter().zip(&t)).enumerate() {
        out.push_str(&merge_list(bl, ol, tl)?);
        out.push_str(&lines(bx[k + 1], ox[k + 1], tx[k + 1])?);
    }
    (split_lists(&out)?.1.len() == b.len()).then_some(out)
}

/// Lists are paired by position, so a list one side removed can leave its place
/// to the next one. `None` when a side has an item in a list that `section` (the
/// base) has elsewhere, or when a base item is there twice and can't tell.
fn same_lists(section: &str, b: &[Items<'_>], sides: [&[Items<'_>]; 2]) -> Option<()> {
    let mut counts = HashMap::<&str, usize>::new();
    for line in section.lines().map(str::trim) {
        if bullet(line).is_some() {
            *counts.entry(line).or_default() += 1;
        }
    }
    fn first<'a>(i: &Item<'a>) -> &'a str {
        i.value.first().map_or("", |l| l.trim())
    }
    for (k, list) in b.iter().enumerate() {
        let own: HashSet<_> = list.items.iter().map(first).collect();
        if own.iter().any(|l| counts.get(l) != Some(&1)) {
            return None;
        }
        let foreign = |l: &str| !own.contains(l) && counts.contains_key(l);
        for side in sides {
            if side.get(k)?.items.iter().map(first).any(foreign) {
                return None;
            }
        }
    }
    Some(())
}

/// Merge the items of one list. An edited item is one removed and one added,
/// so two sides that edit the same item conflict. So do new items on both sides
/// with one name: what they start with (their [`lead`]), their first line or
/// their whole text, read as [`row_key`] does.
fn merge_list(b: &Items<'_>, o: &Items<'_>, t: &Items<'_>) -> Option<String> {
    if o.raw == b.raw {
        return Some(t.raw.to_owned());
    }
    if t.raw == b.raw {
        return Some(o.raw.to_owned());
    }
    let c = Changes::new(&b.items, &o.items, &t.items)?;
    let (on, tn) = c.added();
    if !on.is_empty() && !tn.is_empty() {
        let names = |items: &[&Item<'_>]| -> Option<HashSet<String>> {
            if items.iter().any(|i| unreadable(item_text(i.value[0]))) {
                return None;
            }
            let released = |i: &&Item<'_>| {
                let text = row_key(item_text(i.value[0]));
                let first: Vec<_> = text.split(' ').take(2).collect();
                mentions_version(&first.join(" "))
            };
            let leads: Vec<_> = items.iter().filter_map(|i| lead(i.value[0])).collect();
            if items.iter().any(released) || leads.iter().any(|l| mentions_version(l)) {
                return None;
            }
            let texts = items
                .iter()
                .flat_map(|i| [i.value[0], i.raw])
                .map(|text| row_key(item_text(text)));
            let names = leads.into_iter().chain(texts);
            Some(names.map(|name| trim_name(&name)).collect())
        };
        if !names(&on)?.is_disjoint(&names(&tn)?) {
            return None;
        }
    }
    c.write(false)
}

/// The first line of a list item without its marker and checkbox.
fn item_text(item: &str) -> &str {
    let text = item.trim_start().get(1..).unwrap_or_default().trim_start();
    ["[ ] ", "[x] ", "[X] "]
        .iter()
        .find_map(|p| text.strip_prefix(p))
        .unwrap_or(text)
}

/// What a list item is about: the bold, code or link text it starts with, or
/// else the text before its first `: ` or spaced dash.
fn lead(item: &str) -> Option<String> {
    let text = item_text(item);
    let marked = [("**", "**"), ("__", "__"), ("`", "`"), ("[", "](")]
        .iter()
        .find_map(|(open, close)| Some(text.strip_prefix(open)?.split_once(close)?.0));
    let lead = marked.or_else(|| {
        let ends = [": ", " - ", " \u{2013} ", " \u{2014} "];
        text.get(..ends.iter().filter_map(|end| text.find(end)).min()?)
    })?;
    Some(row_key(lead).trim_end_matches(':').to_owned())
}

/// The marker of a bullet list item (`-`, `*` or `+`), given its line without
/// indentation. A thematic break (`* * *`) is no item.
fn bullet(line: &str) -> Option<char> {
    let marker = line.chars().next().filter(|c| "-*+".contains(*c))?;
    let mut marks = line.chars().filter(|c| !c.is_whitespace());
    (line[1..].starts_with([' ', '\t']) && marks.any(|c| c != marker)).then_some(marker)
}

/// Split a text without tables into its bullet lists and the text around
/// them, as [`split_tables`] does. Only plain lists are read: `None` for one
/// with blank lines between or inside its items, with other text right below
/// it, or with a code block or comment in an item.
fn split_lists(text: &str) -> Option<(Vec<&str>, Vec<Items<'_>>)> {
    let indent = |l: &str| -> usize {
        l.chars()
            .take_while(|c| matches!(c, ' ' | '\t'))
            .map(|c| if c == '\t' { 4 } else { 1 })
            .sum()
    };
    let (mut texts, mut lists) = (Vec::new(), Vec::new());
    let mut opaque = Opaque::default();
    let mut lines = text.split_inclusive('\n').peekable();
    let (mut pos, mut text_start) = (0, 0);
    // Only blank lines since the last list.
    let mut below_list = false;
    while let Some(line) = lines.next() {
        let start = pos;
        pos += line.len();
        let hidden = opaque.covers(line.trim_end_matches(['\n', '\r']));
        if !hidden && line.trim().is_empty() {
            continue;
        }
        let (at, marker) = (indent(line), bullet(line.trim_start()));
        if below_list && (at > 0 || marker.is_some()) {
            return None;
        }
        below_list = false;
        if hidden || at > 3 || marker.is_none() {
            continue;
        }
        let mut items = Vec::new();
        let mut item = start;
        loop {
            let next = lines.next_if(|l| !l.trim().is_empty());
            if let Some(l) = next.filter(|l| indent(l) > at) {
                pos += l.len();
                continue;
            }
            let raw = &text[item..pos];
            if !raw.ends_with('\n') || ["```", "~~~", "<!--"].iter().any(|p| raw.contains(p)) {
                return None;
            }
            let value: Vec<_> = raw.lines().collect();
            items.push(Item {
                key: value.join("\n"),
                value,
                raw,
            });
            let Some(l) = next else {
                break;
            };
            if indent(l) != at || bullet(l.trim_start()) != marker {
                return None;
            }
            item = pos;
            pos += l.len();
        }
        texts.push(&text[text_start..start]);
        text_start = pos;
        below_list = true;
        lists.push(Items {
            raw: &text[start..pos],
            items,
        });
    }
    texts.push(&text[text_start..]);
    Some((texts, lists))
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
            assert_eq!(got, want.map(fm), "{what}");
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
            merge_sections(base, ours, theirs, &line::MergeOptions::default(), false),
            Err(Unsupported)
        ));
    }

    #[test]
    fn both_sides_dropping_a_section_while_adding_others_is_left_to_git() {
        let base = "# A\n\na\n\n# B\n\nb\n\n# C\n\nc\n";
        let ours = "# A\n\na\n\n# C\n\nc\n\n# O\n\no\n";
        let theirs = "# A\n\na\n\n# C\n\nc\n\n# T\n\nt\n";
        assert!(matches!(
            merge_sections(base, ours, theirs, &line::MergeOptions::default(), false),
            Err(Unsupported)
        ));
    }

    #[test]
    fn reordered_list_does_not_restore_a_deleted_item() {
        let base = "# List\n\n- a\n- b\n- c\n\n# Next\n\nn\n\n";
        let ours = base.replace("- a\n- b", "- b\n- a") + "# Ours\n";
        let theirs = base.replace("- a\n", "") + "# Theirs\n";
        assert!(matches!(
            merge_sections(base, &ours, &theirs, &line::MergeOptions::default(), false),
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
        for n in ["README.md", "guide.markdown", "X.MD", "a.mdx", "B.MDX"] {
            assert!(is_markdown_name(n), "{n}");
        }
        for n in [
            "CHANGELOG.md",
            "History.md",
            "changes.markdown",
            "md",
            "CHANGELOG.mdx",
            "mdx",
            "a.txt",
        ] {
            assert!(!is_markdown_name(n), "{n}");
        }
    }

    #[test]
    fn mdx_sections_that_stand_on_their_own() {
        // (text, has code, import/export blocks)
        for (text, code, esm) in [
            ("", false, 0),
            ("a < b, \\<b, \\{x, \\`, é\\é\n", false, 0),
            ("<Tabs>\n\n<A.B id=\"a>b\" on />\n\n</Tabs>\n", false, 0),
            ("<>x</>\n", false, 0),
            ("`<Tabs>` ``{ ` <A>`` and ` alone\n", false, 0),
            ("    ```\n<Tabs> {\n    ```\n", false, 0),
            ("- ```\n  <Tabs>\n  ```\n> ~~~\n> {\n> ~~~\n", false, 0),
            ("Hi {name}.\n", true, 0),
            ("{/* <Tabs> */}\n", true, 0),
            ("<A b={{ c: 1 }} />\n", true, 0),
            ("<A\n  b\n/>\n", true, 0),
            (
                "import A from 'a'\nimport B from 'b'\n\nexport const c = <A>\n",
                false,
                2,
            ),
            ("importing\nexports\n", false, 0),
        ] {
            let facts = mdx_facts(text).unwrap_or_else(|| panic!("{text:?}"));
            assert_eq!((facts.code, facts.esm.len()), (code, esm), "{text:?}");
        }
    }

    #[test]
    fn mdx_sections_that_do_not() {
        for text in [
            "<Tabs>\n",
            "</Tabs>\n",
            "<A><B></A></B>\n",
            "<A b=\"\n",
            "<A b={\"}\"} />\n",
            "<br>\n",
            "<!-- x -->\n",
            "<https://a.b>\n",
            "<3\n",
            "é<",
            "{\n",
            "}\n",
            "{`\n",
            "{/* }\n",
            "```\nx\n",
            "> ```\n> x\n",
            "a ` b <Tabs>\n- c ` d\n",
            "export const a = {\n\n}\n",
            "export const a = `\n",
            "prose\nimport the <Tabs> here\n",
        ] {
            assert!(mdx_facts(text).is_none(), "{text:?}");
        }
    }
}
