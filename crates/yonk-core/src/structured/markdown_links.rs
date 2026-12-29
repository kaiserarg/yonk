//! The last chance of a Markdown or MDX file that [`super::markdown`] leaves in
//! conflict: lines on which the two sides only touched links.
//!
//! A line is read as its visible text plus its links. When no side changes the
//! visible text, the text stays and the links merge one by one: links a side
//! added, and URLs a side changed.
//!
//! Only files whose three versions have the same number of lines are tried, and
//! every changed line must be plain prose (see [`prose_lines`]). Anything else is
//! `None`, and the caller keeps git's conflict: a changed word, a link removed or
//! moved, one URL changed on both sides (also in two places of the file), new
//! links that overlap or touch, a new link to a URL the other side replaced, and
//! everything the scan can't read with certainty. Lines in a `$$` math block, and
//! lines that continue an HTML block, are not prose: Markdown reads no links there.
//!
//! [`super::markdown`] refuses some files on purpose: both sides added one text,
//! table row, list item or heading, or moved one text. This merge must not
//! overrule that, so at most one side may change anything but links in the whole
//! file. Then no text can come from both sides, or come back.

use crate::line::{self, Labels};
use std::collections::{BTreeMap, HashMap};
use std::ops::Range;

/// A `[text](url)`; `start..end` is its text in the visible text of the line.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Link<'a> {
    start: usize,
    end: usize,
    url: &'a str,
}

/// What one side did to URLs, over the whole file.
#[derive(Default)]
struct UrlEdits<'a> {
    /// Old and new URL of each link that kept its text.
    changed: Vec<(&'a str, &'a str)>,
    added: Vec<&'a str>,
}

/// Merge three versions that git's line merge leaves in conflict. `None` on
/// every doubt, and also when git's merge is clean.
pub(super) fn merge(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Option<String> {
    let split = |text| str::split_inclusive(text, '\n').collect::<Vec<&str>>();
    let versions @ [b, o, t] = &[split(base), split(ours), split(theirs)];
    if b.len() != o.len() || b.len() != t.len() {
        return None;
    }
    let runs = changed_runs(b, o, t);
    let changed_in = |side: &[&str], run: &Range<usize>| side[run.clone()] != b[run.clone()];
    let by_both = |run: &Range<usize>| changed_in(o, run) && changed_in(t, run);
    // The cheap way out for nearly every file: git merges it.
    if !runs.iter().any(by_both) {
        return None;
    }
    let opts = line::MergeOptions {
        diff_algorithm,
        ..line::MergeOptions::default()
    };
    let labels = Labels::default();
    if line::merge_lines_with_options(base, ours, theirs, &labels, &opts).is_clean() {
        return None;
    }

    let prose = prose_lines(base)?;
    if prose_lines(ours)? != prose || prose_lines(theirs)? != prose {
        return None;
    }
    if runs.iter().cloned().flatten().any(|i| !prose[i])
        || versions.iter().any(|v| v.iter().any(|l| is_definition(l)))
    {
        return None;
    }

    // The lines of the result that are neither side's line for sure.
    let mut merged: BTreeMap<usize, String> = BTreeMap::new();
    let mut edits = [UrlEdits::default(), UrlEdits::default()];
    // Did ours, did theirs change more than links somewhere?
    let mut rewrote = [false; 2];
    // The end of the last paragraph whose brackets were checked.
    let mut checked = 0;
    for run in &runs {
        if !by_both(run) {
            for i in run.clone() {
                rewrote[0] |= !note_one_sided(b[i], o[i], &mut edits[0]);
                rewrote[1] |= !note_one_sided(b[i], t[i], &mut edits[1]);
            }
            continue;
        }
        // Runs come in order, so one that starts before `checked` is in the
        // paragraph just checked.
        if run.start >= checked {
            checked = links_stay_on_their_line(versions, run)?;
        }
        for i in run.clone() {
            merged.insert(i, merge_line(b[i], o[i], t[i], &mut edits)?);
        }
    }
    if rewrote == [true; 2] || edits_clash(&edits) {
        return None;
    }

    // With the merged lines in all three versions, git must merge the rest to
    // the very text that the line by line reading gives.
    let settled = |side: &[&str]| -> String {
        let line = |(i, l)| merged.get(&i).map_or(l, String::as_str);
        side.iter().copied().enumerate().map(line).collect()
    };
    let taken: Vec<&str> = (0..b.len())
        .map(|i| if o[i] == b[i] { t[i] } else { o[i] })
        .collect();
    let result = settled(&taken);
    let rest =
        line::merge_lines_with_options(&settled(b), &settled(o), &settled(t), &labels, &opts);
    (rest.is_clean() && rest.text == result && prose_lines(&result)? == prose).then_some(result)
}

/// The runs of neighbouring lines that a side changed.
fn changed_runs(b: &[&str], o: &[&str], t: &[&str]) -> Vec<Range<usize>> {
    let mut runs: Vec<Range<usize>> = Vec::new();
    for i in (0..b.len()).filter(|&i| b[i] != o[i] || b[i] != t[i]) {
        match runs.last_mut() {
            Some(run) if run.end == i => run.end = i + 1,
            _ => runs.push(i..i + 1),
        }
    }
    runs
}

/// Do the brackets balance on each line of the paragraphs around `run`, in
/// every version? If so, the line where they end. If not, a link may span lines.
fn links_stay_on_their_line(versions: &[Vec<&str>; 3], run: &Range<usize>) -> Option<usize> {
    let blank = |i: usize| versions.iter().all(|v| v[i].trim().is_empty());
    let len = versions[0].len();
    let start = (0..run.start).rev().find(|&i| blank(i)).unwrap_or(0);
    let end = (run.end..len).find(|&i| blank(i)).unwrap_or(len);
    versions
        .iter()
        .all(|v| v[start..end].iter().all(|l| brackets(l).is_some()))
        .then_some(end)
}

/// Merge one line of a run that both sides changed.
fn merge_line<'a>(
    base: &'a str,
    ours: &'a str,
    theirs: &'a str,
    edits: &mut [UrlEdits<'a>; 2],
) -> Option<String> {
    let (text, b) = parse_line(base)?;
    let (ours_text, o) = parse_line(ours)?;
    let (theirs_text, t) = parse_line(theirs)?;
    if ours_text != text || theirs_text != text {
        return None;
    }
    for (side, edits) in [&o, &t].into_iter().zip(edits) {
        note_edits(&b, side, edits)?;
    }
    // Per span: the URL in each version.
    let mut spans: BTreeMap<(usize, usize), [Option<&str>; 3]> = BTreeMap::new();
    for (version, links) in [&b, &o, &t].into_iter().enumerate() {
        for l in links {
            spans.entry((l.start, l.end)).or_default()[version] = Some(l.url);
        }
    }
    let mut links: Vec<Link<'_>> = Vec::with_capacity(spans.len());
    let mut last_is_new = false;
    for ((start, end), urls) in spans {
        let url = match urls {
            [Some(b), Some(o), Some(t)] if o == b || o == t => t,
            [Some(b), Some(o), Some(t)] if t == b => o,
            [None, Some(o), Some(t)] if o == t => o,
            [None, Some(url), None] | [None, None, Some(url)] => url,
            _ => return None,
        };
        let is_new = urls[0].is_none();
        if let Some(last) = links.last() {
            if start < last.end || (start == last.end && (is_new || last_is_new)) {
                return None;
            }
        }
        last_is_new = is_new;
        links.push(Link { start, end, url });
    }
    let line = write_line(&text, &links)?;
    (parse_line(&line)? == (text, links)).then_some(line)
}

/// The line with this visible text and these links.
fn write_line(text: &str, links: &[Link<'_>]) -> Option<String> {
    let mut line = String::with_capacity(text.len() + 64);
    let mut pos = 0;
    for l in links {
        line.push_str(text.get(pos..l.start)?);
        line.push('[');
        line.push_str(text.get(l.start..l.end)?);
        line.push_str("](");
        line.push_str(l.url);
        line.push(')');
        pos = l.end;
    }
    line.push_str(text.get(pos..)?);
    Some(line)
}

/// Record how the links of `side` differ from those of `base`, for a line with
/// the same visible text. `None` when a link of base is gone.
fn note_edits<'a>(base: &[Link<'a>], side: &[Link<'a>], edits: &mut UrlEdits<'a>) -> Option<()> {
    let mut left: HashMap<(usize, usize), &str> =
        base.iter().map(|l| ((l.start, l.end), l.url)).collect();
    for l in side {
        match left.remove(&(l.start, l.end)) {
            Some(old) if old != l.url => edits.changed.push((old, l.url)),
            Some(_) => {}
            None => edits.added.push(l.url),
        }
    }
    left.is_empty().then_some(())
}

/// [`note_edits`] for a line of a run that only one side changed, whose line is
/// taken whatever it holds. `false` when more than links changed, or when that
/// can't be told because a version of the line can't be read.
fn note_one_sided<'a>(base: &'a str, side: &'a str, edits: &mut UrlEdits<'a>) -> bool {
    if base == side {
        return true;
    }
    match (parse_line(base), parse_line(side)) {
        (Some((text, b)), Some((side_text, s))) if text == side_text => {
            // A removed link is that side's own business here.
            let _ = note_edits(&b, &s, edits);
            true
        }
        _ => false,
    }
}

/// Do the two sides disagree about a URL, wherever in the file they use it? They
/// do when both replaced it, with different URLs, and when one side writes a
/// link to a URL that the other replaced.
fn edits_clash([ours, theirs]: &[UrlEdits<'_>; 2]) -> bool {
    let mut new_by_old: HashMap<&str, Vec<&str>> = HashMap::new();
    for (old, new) in &ours.changed {
        new_by_old.entry(old).or_default().push(new);
    }
    let both_replaced = theirs.changed.iter().any(|(old, new)| {
        new_by_old
            .get(old)
            .is_some_and(|news| news.iter().any(|n| n != new))
    });
    let links_to_replaced = |side: &UrlEdits<'_>, other: &UrlEdits<'_>| {
        let replaced: Vec<&str> = other.changed.iter().map(|(old, _)| page(old)).collect();
        let written = side.changed.iter().map(|(_, new)| new);
        !replaced.is_empty()
            && side
                .added
                .iter()
                .chain(written)
                .any(|url| replaced.contains(&page(url)))
    };
    both_replaced || links_to_replaced(ours, theirs) || links_to_replaced(theirs, ours)
}

/// A URL without its `#fragment` and trailing `/`.
fn page(url: &str) -> &str {
    let url = url.split('#').next().unwrap_or(url);
    url.strip_suffix('/').unwrap_or(url)
}

/// Read a line (its line ending included) as its visible text and its links.
/// The text is everything but the `[`, `](url)` of the links, so code spans,
/// emphasis and brackets that make no link are part of it.
fn parse_line(line: &str) -> Option<(String, Vec<Link<'_>>)> {
    if containers(line).deep {
        return None;
    }
    let closes: HashMap<usize, usize> = brackets(line)?.into_iter().collect();
    let mut text = String::with_capacity(line.len());
    let mut links = Vec::new();
    // The link being read: where its text starts in `text`, where its `]` is.
    let mut open: Option<(usize, usize)> = None;
    let mut pos = 0;
    while let Some(at) = line[pos..].find(['[', ']', '`', '\\', '<', '{', '}', '|', '!']) {
        let at = pos + at;
        text.push_str(&line[pos..at]);
        let rest = &line[at..];
        let mut len = 1;
        match rest.as_bytes()[0] {
            b'`' => len = code_span(rest)?,
            b'!' if !rest.starts_with("![") => {}
            b'[' => {
                // A link in a link's text, or brackets there: not sure.
                if open.is_some() {
                    return None;
                }
                let close = *closes.get(&at)?;
                if line[close..].starts_with("](") {
                    open = Some((text.len(), close));
                    pos = at + 1;
                    continue;
                }
            }
            b']' => {
                if let Some((start, close)) = open.take() {
                    if close != at || text[start..].trim().is_empty() {
                        return None;
                    }
                    let (url, _) = rest.strip_prefix("](")?.split_once(')')?;
                    if !is_plain_url(url) {
                        return None;
                    }
                    links.push(Link {
                        start,
                        end: text.len(),
                        url,
                    });
                    pos = at + 2 + url.len() + 1;
                    continue;
                }
                if rest.starts_with("][") || rest.starts_with("](") {
                    return None;
                }
            }
            _ => return None,
        }
        text.push_str(&rest[..len]);
        pos = at + len;
    }
    text.push_str(&line[pos..]);
    open.is_none().then_some((text, links))
}

/// A URL without anything that Markdown or MDX could read differently.
fn is_plain_url(url: &str) -> bool {
    !url.is_empty()
        && !url.contains(|c: char| {
            c.is_whitespace() || c.is_control() || "\"'()[]\\`<>{}|".contains(c)
        })
}

/// The bracket pairs of a line, outside code spans. `None` when they don't
/// balance, or a code span doesn't end on the line.
fn brackets(line: &str) -> Option<Vec<(usize, usize)>> {
    let (mut pairs, mut open) = (Vec::new(), Vec::new());
    let mut pos = 0;
    while let Some(at) = line[pos..].find(['[', ']', '`', '\\']) {
        pos += at;
        match line.as_bytes()[pos] {
            b'`' => {
                pos += code_span(&line[pos..])?;
                continue;
            }
            b'\\' => {
                pos += escape(&line[pos..]);
                continue;
            }
            b'[' => open.push(pos),
            _ => pairs.push((open.pop()?, pos)),
        }
        pos += 1;
    }
    open.is_empty().then_some(pairs)
}

/// The length of the backslash escape that `text` starts with.
fn escape(text: &str) -> usize {
    let escapes = text[1..].starts_with(|c: char| c.is_ascii_punctuation());
    1 + usize::from(escapes)
}

/// The length of the code span that `text` starts with. `None` when it doesn't
/// end on its line.
fn code_span(text: &str) -> Option<usize> {
    let line = text.split('\n').next()?;
    let mut rest = line.trim_start_matches('`');
    let ticks = line.len() - rest.len();
    while let Some(at) = rest.find('`') {
        let after = rest[at..].trim_start_matches('`');
        if rest.len() - at - after.len() == ticks {
            return Some(line.len() - after.len());
        }
        rest = after;
    }
    None
}

/// What a line starts with before its own text.
struct Containers {
    /// The length of the indent, `>` and list markers.
    len: usize,
    /// There is a `>` among them.
    quoted: bool,
    /// Some indent has a tab or four spaces: this may be indented code.
    deep: bool,
}

fn containers(line: &str) -> Containers {
    let (mut quoted, mut deep) = (false, false);
    let mut rest = line;
    loop {
        let text = rest.trim_start_matches([' ', '\t']);
        let indent = &rest[..rest.len() - text.len()];
        deep |= indent.len() >= 4 || indent.contains('\t');
        rest = text;
        if let Some(inner) = rest.strip_prefix('>') {
            quoted = true;
            rest = inner;
            continue;
        }
        let number = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let inner = if number.len() < rest.len() {
            number.strip_prefix(['.', ')'])
        } else {
            rest.strip_prefix(['-', '*', '+'])
        };
        match inner.filter(|i| i.starts_with([' ', '\t'])) {
            Some(inner) => rest = inner,
            None => break,
        }
    }
    Containers {
        len: line.len() - rest.len(),
        quoted,
        deep,
    }
}

/// Could `line` be a reference definition (`[id]: url`) or a footnote? With one
/// in the file, brackets that look like text may be links.
fn is_definition(line: &str) -> bool {
    let text = &line[containers(line).len..];
    text.starts_with('[') && text.contains("]:")
}

/// Which lines are plain prose: outside front matter, code fences, comments, tags
/// and elements, `{expressions}`, `import`/`export` blocks, `$$` math blocks and
/// the lines that continue an HTML block (see [`mark_blocks`]). Markdown and MDX
/// read some of these differently; a line that is code in either is not prose.
/// `None` when something is left open or can't be read.
fn prose_lines(text: &str) -> Option<Vec<bool>> {
    if text.replace("\r\n", "\n").contains('\r') {
        return None;
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut prose = vec![true; lines.len()];
    // Front matter and code fences. Not `import`/`export` blocks: plain Markdown
    // reads those as text.
    let mut code = vec![false; lines.len()];
    let mut i = 0;
    if let Some(mark @ ("---" | "+++")) = lines.first().map(|l| l.trim_end()) {
        let end = 1 + lines.iter().skip(1).position(|l| l.trim_end() == mark)?;
        i = end + 1;
        prose[..i].fill(false);
        code[..i].fill(true);
    }
    // Where line `i` starts, and where it ends.
    let mut start: usize = lines[..i].iter().map(|l| l.len()).sum();
    let mut open: Vec<&str> = Vec::new();
    while i < lines.len() {
        let fenced = fence(&lines[i..])?;
        if let Some(n) = match fenced {
            Some(n) => Some(n),
            None => module_code(&lines[i..])?,
        } {
            code[i..i + n].fill(fenced.is_some());
            prose[i..i + n].fill(false);
            start += lines[i..i + n].iter().map(|l| l.len()).sum::<usize>();
            i += n;
            continue;
        }
        let mut end = start + lines[i].len();
        prose[i] &= open.is_empty();
        let mut pos = start;
        while let Some(at) = text[pos..end].find(['\\', '`', '{', '}', '<']) {
            pos += at;
            let rest = &text[pos..];
            let len = match rest.as_bytes()[0] {
                b'\\' => escape(rest),
                b'`' => code_span(rest)?,
                b'{' => expression(rest)?,
                b'<' if rest.starts_with("<!--") => 4 + rest[4..].find("-->")? + 3,
                b'<' if rest[1..].starts_with(char::is_whitespace) => 1,
                b'<' => {
                    let tag = tag(rest)?;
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
            if !matches!(rest.as_bytes()[0], b'\\' | b'`') {
                prose[i] = false;
            }
            pos += len;
            while pos > end {
                i += 1;
                end += lines.get(i)?.len();
                prose[i] = false;
            }
        }
        start = end;
        i += 1;
    }
    if !open.is_empty() {
        return None;
    }
    mark_blocks(&lines, &code, &mut prose);
    Some(prose)
}

/// An open `$$` block.
struct Math {
    /// How many `$` opened it.
    dollars: usize,
    /// What comes before its `$$`: the length, and the number of `>`.
    column: usize,
    quotes: usize,
    /// The opener is on a line that is prose otherwise, so it surely is one.
    certain: bool,
}

/// Take the lines of `$$` math blocks, and those that continue an HTML block (up
/// to the next blank line), out of `prose`. This never adds a line to it.
///
/// A `$$` paired wrongly would turn math into prose, so on any doubt about where
/// a block starts or ends, every line from there on is taken out.
fn mark_blocks(lines: &[&str], code: &[bool], prose: &mut [bool]) {
    // What Markdown calls blank; `trim` would also strip a no-break space.
    const SPACE: [char; 4] = [' ', '\t', '\r', '\n'];
    let mut html = false;
    let mut math: Option<Math> = None;
    for (i, line) in lines.iter().enumerate() {
        if code[i] && math.is_none() {
            continue;
        }
        let outer = containers(line);
        let own = &line[outer.len..];
        if !code[i] {
            if line.trim_matches(SPACE).is_empty() {
                html = false;
            } else if let Some(tag) = own.strip_prefix('<') {
                // A comment ends on the line of its `-->`.
                html |= !tag.starts_with("!--") && !tag.starts_with(char::is_whitespace);
            }
        }
        let certain = prose[i] && !html;
        prose[i] = certain;

        if let Some(block) = &math {
            prose[i] = false;
            let text = line.trim_start_matches([' ', '\t', '>']);
            let prefix = &line[..line.len() - text.len()];
            let text = text.trim_end_matches(SPACE);
            // The opener was in a comment or an element that has ended, or the
            // quote or list item of the block has.
            let left = (certain && !block.certain)
                || prefix.matches('>').count() != block.quotes
                || (!text.is_empty() && prefix.len() < block.column);
            let closes = text.len() == block.dollars
                && text.bytes().all(|b| b == b'$')
                && prefix.len() == block.column
                && !prefix.contains('\t')
                && !code[i];
            if left || (!closes && text.contains("$$")) {
                prose[i..].fill(false);
                return;
            }
            if closes {
                math = None;
            }
        } else if own.starts_with("$$") {
            prose[i] = false;
            let rest = own.trim_start_matches('$');
            let (mark, others) = (&own[..own.len() - rest.len()], rest.matches('$').count());
            if !outer.deep && others == 0 {
                math = Some(Math {
                    dollars: mark.len(),
                    column: outer.len,
                    quotes: line[..outer.len].matches('>').count(),
                    certain,
                });
            } else if outer.deep || others != mark.len() || !rest.contains(mark) {
                // Not math on one line (`$$x$$`) either.
                prose[i..].fill(false);
                return;
            }
        }
    }
}

/// How many lines the fenced code block takes that the first line opens, if it
/// does. `None` when it isn't closed, or Markdown and MDX may not agree on where:
/// its lines must not start left of the fence, and its end not right of it.
fn fence(lines: &[&str]) -> Option<Option<usize>> {
    let Some(first) = lines.first() else {
        return Some(None);
    };
    let outer = containers(first);
    let opener = &first[outer.len..];
    let Some(ch) = opener.chars().next().filter(|c| "`~".contains(*c)) else {
        return Some(None);
    };
    let info = opener.trim_start_matches(ch);
    let ticks = opener.len() - info.len();
    if ticks < 3 || (ch == '`' && info.contains('`')) {
        return Some(None);
    }
    for (i, line) in lines.iter().enumerate().skip(1) {
        if outer.quoted && !line.trim_start().starts_with('>') {
            return None;
        }
        let code = line.trim_start_matches([' ', '\t', '>']);
        if code.trim().is_empty() {
            continue;
        }
        let column = line.len() - code.len();
        if column < outer.len {
            return None;
        }
        let after = code.trim_start_matches(ch);
        if code.len() - after.len() >= ticks && after.trim().is_empty() {
            return (column == outer.len).then_some(Some(i + 1));
        }
    }
    None
}

/// How many lines the `import` or `export` paragraph takes that the first line
/// starts, if it does. `None` when it may go on after the blank line, or hides the
/// start of something else.
fn module_code(lines: &[&str]) -> Option<Option<usize>> {
    let starts = |line: &&str| {
        ["import", "export"].iter().any(|word| {
            line.strip_prefix(word).is_some_and(|after| {
                after.starts_with(|c: char| c.is_whitespace() || "{*'\"".contains(c))
            })
        })
    };
    if !lines.first().is_some_and(starts) {
        return Some(None);
    }
    let block = lines.iter().take_while(|l| !l.trim().is_empty());
    let (mut len, mut depth) = (0, [0i64; 3]);
    let (mut ticks, mut comments) = (0usize, 0i64);
    for line in block {
        len += 1;
        if line.contains("<!--") || line.contains("~~~") {
            return None;
        }
        comments += line.matches("/*").count() as i64 - line.matches("*/").count() as i64;
        for b in line.bytes() {
            match b {
                b'{' => depth[0] += 1,
                b'}' => depth[0] -= 1,
                b'(' => depth[1] += 1,
                b')' => depth[1] -= 1,
                b'[' => depth[2] += 1,
                b']' => depth[2] -= 1,
                b'`' => ticks += 1,
                _ => {}
            }
        }
    }
    (depth == [0; 3] && comments == 0 && ticks % 2 == 0).then_some(Some(len))
}

/// The length of the `{expression}` that `text` starts with, reading its strings
/// and comments.
fn expression(text: &str) -> Option<usize> {
    let mut depth = 0usize;
    let mut pos = 0;
    while let Some(at) = text[pos..].find(['{', '}', '"', '\'', '`', '/', '~', '<', '\\']) {
        pos += at;
        let rest = &text[pos..];
        pos += match rest.as_bytes()[0] {
            b'{' => {
                depth += 1;
                1
            }
            b'}' if depth == 1 => return Some(pos + 1),
            b'}' => {
                depth -= 1;
                1
            }
            quote @ (b'"' | b'\'') => {
                let quote = char::from(quote);
                let (string, _) = rest[1..].split_once(quote)?;
                if string.contains(['\n', '\\']) {
                    return None;
                }
                string.len() + 2
            }
            b'`' => {
                let (string, _) = rest[1..].split_once('`')?;
                if string.contains('\\')
                    || string.matches('{').count() != string.matches('}').count()
                {
                    return None;
                }
                string.len() + 2
            }
            b'/' if rest.starts_with("/*") => 2 + rest[2..].find("*/")? + 2,
            b'/' if rest.starts_with("//") => rest.find('\n')?,
            b'~' if rest.starts_with("~~~") => return None,
            b'<' if rest.starts_with("<!--") => return None,
            b'\\' => return None,
            _ => 1,
        };
    }
    None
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
}

/// The HTML or JSX tag that `text` starts with. `None` when it isn't finished in
/// its paragraph or isn't one (`<https://...>`, `<3`).
fn tag(text: &str) -> Option<Tag<'_>> {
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
    let kind = loop {
        let c = rest.chars().next()?;
        let after = &rest[c.len_utf8()..];
        rest = match c {
            '>' => {
                rest = after;
                break if closes {
                    TagKind::Close
                } else {
                    TagKind::Open
                };
            }
            c if c.is_whitespace() => after,
            _ if closes => return None,
            '/' if after.starts_with('>') => {
                rest = &after[1..];
                break TagKind::Empty;
            }
            '"' | '\'' => after.split_once(c)?.1,
            '{' => &rest[expression(rest)?..],
            c if in_name(c) || c == '=' => after,
            _ => return None,
        };
    };
    let len = text.len() - rest.len();
    let blank_line = text[..len].lines().any(|l| l.trim().is_empty());
    (!blank_line).then_some(Tag { kind, name, len })
}
