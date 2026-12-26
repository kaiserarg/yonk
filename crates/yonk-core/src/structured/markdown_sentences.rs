//! The very last chance of a Markdown or MDX file that [`super::markdown`] and
//! [`super::markdown_links`] leave in conflict: a paragraph on one long line of
//! which the two sides changed different sentences.
//!
//! The sentences are merged by position. Both sides may change one sentence only
//! when one of them changed nothing but blanks (`OAuth2.0` to `OAuth 2.0`), away
//! from the words the other changed.
//!
//! Every doubt is `None`, and the caller keeps git's conflict: neighbouring
//! sentences both changed, a sentence moved, split, joined or written anew, any
//! change to code or to a link's URL, and every line that is not surely a plain
//! paragraph. Where it is not clear that a sentence ends, it goes on: a sentence
//! read too long makes a conflict, one read too short could make a wrong merge.
//!
//! [`super::markdown`] refuses some files on purpose, such as those in which both
//! sides added one text, row, list item or heading. [`keeps_every_edit`] looks
//! for these again, so that this merge does not overrule it.

use crate::line::{self, Labels};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;

/// What may stand between the end of a sentence and the blank after it.
const CLOSERS: [char; 5] = [')', '"', '\'', '*', '_'];

/// Abbreviations of four letters and more: the `.` after one ends no sentence.
/// Shorter words and words with a capital (`Proc.`, `Sept.`) never end one either,
/// so this is for those written in small letters.
const ABBREVIATIONS: &[&str] = &[
    "abbr", "abbrev", "acad", "addl", "admin", "approx", "appt", "assn", "assoc", "asst", "attn",
    "auth", "biol", "blvd", "bros", "calc", "capt", "cert", "chap", "chem", "cmdr", "coll", "comp",
    "conf", "config", "const", "cont", "coop", "corp", "decl", "dept", "diff", "dist", "econ",
    "elec", "elem", "encl", "engr", "equiv", "exec", "excl", "expt", "figs", "govt", "hist",
    "hosp", "illus", "impl", "incl", "inst", "intl", "intro", "lang", "math", "mech", "messrs",
    "mgmt", "mins", "misc", "natl", "oper", "orig", "paras", "pharm", "phys", "prelim", "pres",
    "prev", "prob", "proc", "prod", "prof", "prov", "psych", "publ", "refs", "repr", "resp",
    "sched", "secs", "sect", "sept", "spec", "stat", "subj", "supp", "suppl", "supt", "symp",
    "tech", "temp", "trans", "transl", "univ", "vers", "vols",
];

/// Merge three versions that git's line merge leaves in conflict. `None` on
/// every doubt, and also when git's merge is clean.
pub(super) fn merge(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Option<String> {
    // Base lines that a side turned into one other line, and which.
    let replaced = |side| -> BTreeMap<usize, usize> {
        line::diff_ranges(base, side, diff_algorithm)
            .into_iter()
            .filter(|(old, new)| old.len() == 1 && new.len() == 1)
            .map(|(old, new)| (old.start, new.start))
            .collect()
    };
    let by_ours = replaced(ours);
    let by_theirs = replaced(theirs);
    let by_both: Vec<[usize; 3]> = by_ours
        .iter()
        .filter_map(|(&b, &o)| Some([b, o, *by_theirs.get(&b)?]))
        .collect();
    if by_both.is_empty() {
        return None;
    }
    let texts = [base, ours, theirs];
    let opts = line::MergeOptions {
        diff_algorithm,
        ..line::MergeOptions::default()
    };
    let labels = Labels::default();
    if line::merge_lines_with_options(base, ours, theirs, &labels, &opts).is_clean()
        || texts
            .iter()
            .any(|t| t.starts_with('\u{feff}') || has_lone_cr(t))
    {
        return None;
    }

    let versions = texts.map(|t| t.split_inclusive('\n').collect::<Vec<&str>>());
    let mut merged: Vec<([usize; 3], String)> = Vec::with_capacity(by_both.len());
    for at in by_both {
        merged.push((at, merge_paragraph(&versions, at)?));
    }

    // With the merged lines in all three versions, git must merge the rest.
    let settled = [0, 1, 2].map(|v| {
        let mut lines = versions[v].clone();
        for (at, text) in &merged {
            if let Some(line) = lines.get_mut(at[v]) {
                *line = text;
            }
        }
        lines.concat()
    });
    let [b, o, t] = &settled;
    let result = line::merge_lines_with_options(b, o, t, &labels, &opts);
    (result.is_clean() && keeps_every_edit([b, o, t], &result.text)).then_some(result.text)
}

/// Is there a `\r` that ends no line?
fn has_lone_cr(text: &str) -> bool {
    text.split_inclusive('\n')
        .any(|l| l.strip_suffix("\r\n").unwrap_or(l).contains('\r'))
}

/// A line without its line ending, and the ending.
fn split_ending(line: &str) -> (&str, &str) {
    let text = line.trim_end_matches(['\r', '\n']);
    (text, &line[text.len()..])
}

/// Merge the paragraph at line `at` of each version, a line that both sides
/// changed. The result has its line ending.
fn merge_paragraph(versions: &[Vec<&str>; 3], at: [usize; 3]) -> Option<String> {
    let mut lines = [""; 3];
    let mut endings = [""; 3];
    for v in 0..3 {
        let version = &versions[v];
        (lines[v], endings[v]) = split_ending(version.get(at[v])?);
        let blank = |i: usize| version.get(i).map_or(true, |l| l.trim().is_empty());
        if !(at[v].checked_sub(1).map_or(true, blank)
            && blank(at[v] + 1)
            && is_plain(lines[v])
            && prose_follows(version.get(..at[v])?))
        {
            return None;
        }
    }
    if endings[0] != endings[1] || endings[0] != endings[2] {
        return None;
    }
    let merged = merge_line(lines, &Elsewhere { versions, at })?;
    // Each of the four lines is where we think it is, and nowhere else.
    for (home, line) in lines.iter().chain([&merged.as_str()]).enumerate() {
        for (v, version) in versions.iter().enumerate() {
            let count = version.iter().filter(|l| l.trim() == *line).count();
            if count != usize::from(v == home) {
                return None;
            }
        }
    }
    Some(merged + endings[0])
}

/// Does `line` read as a plain paragraph, without anything that Markdown or MDX
/// could take for something else?
fn is_plain(line: &str) -> bool {
    let after_bold = line.strip_prefix("**").unwrap_or(line);
    after_bold.starts_with(|c: char| c.is_alphabetic() || c == '`' || c == '[')
        && !is_module_code(line)
        && !line.ends_with(' ')
        && !["  ", "]:", "!["].iter().any(|s| line.contains(s))
        && !line.contains(|c: char| {
            c.is_control() || (c.is_whitespace() && c != ' ') || "<>{}|\\$".contains(c)
        })
}

fn is_module_code(line: &str) -> bool {
    line.starts_with("import") || line.starts_with("export")
}

/// Is what comes after `lines` prose, not front matter, code, a comment or an
/// element? `false` when it isn't sure.
fn prose_follows(lines: &[&str]) -> bool {
    let mut rest = lines.iter();
    if let Some(mark @ ("---" | "+++")) = lines.first().map(|l| l.trim_end()) {
        rest.next();
        if !rest.any(|l| l.trim_end() == mark) {
            return false;
        }
    }
    while let Some(line) = rest.next() {
        if let Some(fence) = Fence::open(line) {
            // Its lines must not start left of it, nor its end right of it, or
            // Markdown and MDX may not agree on where it ends.
            loop {
                let Some(line) = rest.next() else {
                    return false;
                };
                let code = line.trim_start_matches([' ', '\t', '>']);
                if code.trim().is_empty() {
                    continue;
                }
                let column = line.len() - code.len();
                if column < fence.column || (fence.quoted && !line.trim_start().starts_with('>')) {
                    return false;
                }
                let after = code.trim_start_matches(fence.mark);
                if code.len() - after.len() >= fence.len && after.trim().is_empty() {
                    if column != fence.column {
                        return false;
                    }
                    break;
                }
            }
            continue;
        }
        let Some((mask, _)) = mask_code(line) else {
            return false;
        };
        let opens_tag = mask
            .match_indices('<')
            .any(|(at, _)| !mask[at + 1..].starts_with(char::is_whitespace));
        if opens_tag || mask.contains(['{', '}']) || mask.contains("/*") || mask.contains("$$") {
            return false;
        }
    }
    true
}

/// The start of a fenced code block.
struct Fence {
    mark: char,
    len: usize,
    /// Where it starts, after the indent, `>` and list markers.
    column: usize,
    quoted: bool,
}

impl Fence {
    fn open(line: &str) -> Option<Fence> {
        let text = without_markers(line);
        let mark = text.chars().next().filter(|c| "`~".contains(*c))?;
        let info = text.trim_start_matches(mark);
        let len = text.len() - info.len();
        let column = line.len() - text.len();
        (len >= 3 && !(mark == '`' && info.contains('`'))).then(|| Fence {
            mark,
            len,
            column,
            quoted: line[..column].contains('>'),
        })
    }
}

/// `line` without its indent, `>` and list markers.
fn without_markers(line: &str) -> &str {
    let mut rest = line;
    loop {
        rest = rest.trim_start_matches([' ', '\t', '>']);
        let number = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let inner = if number.len() < rest.len() {
            number.strip_prefix(['.', ')'])
        } else {
            rest.strip_prefix(['-', '*', '+'])
        };
        match inner.filter(|i| i.starts_with([' ', '\t'])) {
            Some(inner) => rest = inner,
            None => return rest,
        }
    }
}

/// `line` with every byte of its code spans turned into a backtick and every
/// backslash escape into blanks, so that offsets stay the same, and the spans.
/// `None` when a span doesn't end on the line.
fn mask_code(line: &str) -> Option<(String, Vec<&str>)> {
    let mut mask = String::with_capacity(line.len());
    let mut spans = Vec::new();
    let mut rest = line;
    while let Some(at) = rest.find(['`', '\\']) {
        mask.push_str(&rest[..at]);
        rest = &rest[at..];
        let len = if let Some(escaped) = rest.strip_prefix('\\') {
            let len = 1 + usize::from(escaped.starts_with(|c: char| c.is_ascii_punctuation()));
            mask.push_str(&" ".repeat(len));
            len
        } else {
            let len = code_span(rest)?;
            mask.push_str(&"`".repeat(len));
            spans.push(&rest[..len]);
            len
        };
        rest = &rest[len..];
    }
    mask.push_str(rest);
    Some((mask, spans))
}

/// The length of the code span that `text` starts with, if it ends.
fn code_span(text: &str) -> Option<usize> {
    let mut rest = text.trim_start_matches('`');
    let ticks = text.len() - rest.len();
    while let Some(at) = rest.find('`') {
        let after = rest[at..].trim_start_matches('`');
        if rest.len() - at - after.len() == ticks {
            return Some(text.len() - after.len());
        }
        rest = after;
    }
    None
}

/// One version of the line, read.
struct Paragraph<'a> {
    line: &'a str,
    /// The sentences; one blank stands between two of them.
    sentences: Vec<&'a str>,
    /// How many times a sentence might end before the end of the line.
    stops: usize,
    code: Vec<&'a str>,
    urls: Vec<&'a str>,
}

impl<'a> Paragraph<'a> {
    /// `None` when brackets, quotes or emphasis go over the end of a sentence.
    fn read(line: &'a str) -> Option<Self> {
        let (mask, code) = mask_code(line)?;
        let mut sentences = Vec::new();
        let (mut start, mut stops) = (0, 0);
        for (at, _) in mask.match_indices(' ') {
            let before = &mask[start..at];
            stops += usize::from(may_end_sentence(before));
            if ends_sentence(before) && mask[at + 1..].starts_with(starts_sentence) {
                is_balanced(before).then_some(())?;
                sentences.push(&line[start..at]);
                start = at + 1;
            }
        }
        is_balanced(&mask[start..]).then_some(())?;
        sentences.push(&line[start..]);
        let mut urls = Vec::new();
        for (at, _) in mask.match_indices("](") {
            let (url, _) = line[at + 2..].split_once(')')?;
            urls.push(url);
        }
        Some(Paragraph {
            line,
            sentences,
            stops,
            code,
            urls,
        })
    }
}

fn starts_sentence(c: char) -> bool {
    c.is_uppercase() || "`[*\"(".contains(c)
}

fn may_end_sentence(text: &str) -> bool {
    text.trim_end_matches(CLOSERS)
        .trim_end_matches(['”', '’', '»', ']'])
        .ends_with(['.', '!', '?', ';', '…'])
}

/// Does a sentence surely end with `text`, given that a new one may start next?
fn ends_sentence(text: &str) -> bool {
    if let Some(text) = text.strip_suffix('?') {
        return !last_word(text).contains(char::is_uppercase);
    }
    // A `?` before a closer, or any mark before a quote, may only end a title:
    // `the "Need help?" Button`.
    let Some(text) = text.trim_end_matches([')', '*', '_']).strip_suffix('.') else {
        return false;
    };
    let word = last_word(text);
    text.ends_with([')', ']', '`'])
        || (word.chars().count() >= 4
            && !word.contains(char::is_uppercase)
            && !ABBREVIATIONS.contains(&word))
}

/// The letters that `text` ends with.
fn last_word(text: &str) -> &str {
    &text[text.trim_end_matches(char::is_alphabetic).len()..]
}

/// Do the brackets, quotes and emphasis marks of a sentence close in it?
///
/// A run such as `**` is one mark, which only an equal run closes. That is
/// stricter than Markdown, where `***a** b*` is fine.
fn is_balanced(mask: &str) -> bool {
    let mut open: Vec<&str> = Vec::new();
    let mut before = "";
    let mut rest = mask;
    while let Some(at) = rest.find(['(', ')', '[', ']', '*', '_', '~']) {
        if at > 0 {
            before = &rest[..at];
        }
        rest = &rest[at..];
        // Every mark is one byte.
        let len = match rest.chars().next() {
            Some(c @ ('*' | '_' | '~')) => rest.len() - rest.trim_start_matches(c).len(),
            _ => 1,
        };
        let (mark, after) = rest.split_at(len);
        let opened_by = match mark {
            ")" => "(",
            "]" => "[",
            run => run,
        };
        let is_run = opened_by == mark && !matches!(mark, "(" | "[");
        if opened_by != mark || (is_run && open.last() == Some(&mark)) {
            // A run after a blank closes nothing.
            if open.pop() != Some(opened_by) || (is_run && before.ends_with(' ')) {
                return false;
            }
        } else if is_run && (after.is_empty() || after.starts_with(' ')) {
            // A run before a blank opens nothing.
            return false;
        } else {
            open.push(mark);
        }
        before = mark;
        rest = after;
    }
    open.is_empty() && mask.matches('"').count() % 2 == 0
}

/// The three versions without the line being merged.
struct Elsewhere<'a> {
    versions: &'a [Vec<&'a str>; 3],
    at: [usize; 3],
}

impl Elsewhere<'_> {
    /// Does another line of some version hold this sentence?
    fn has(&self, sentence: &str) -> bool {
        let text = sentence.trim_end_matches(|c: char| CLOSERS.contains(&c) || ".!?".contains(c));
        self.versions.iter().zip(self.at).any(|(version, at)| {
            let mut lines = version.iter().enumerate();
            lines.any(|(i, l)| i != at && l.contains(text))
        })
    }
}

fn merge_line(lines: [&str; 3], elsewhere: &Elsewhere<'_>) -> Option<String> {
    let [line_b, line_o, line_t] = lines;
    let b = &Paragraph::read(line_b)?;
    let o = &Paragraph::read(line_o)?;
    let t = &Paragraph::read(line_t)?;
    let count = b.sentences.len();
    for side in [o, t] {
        // A sentence more, less, split or joined, or a change to code or a URL.
        if side.sentences.len() != count
            || side.stops != b.stops
            || side.code != b.code
            || side.urls != b.urls
        {
            return None;
        }
    }
    if both_count_a_word_the_same_way(b.line, o.line, t.line) {
        return None;
    }

    let changed = |side: &Paragraph<'_>, i: usize| side.sentences[i] != b.sentences[i];
    let mut merged: Vec<String> = Vec::with_capacity(count);
    for i in 0..count {
        let next_to =
            |side| (i > 0 && changed(side, i - 1)) || (i + 1 < count && changed(side, i + 1));
        let (by_ours, by_theirs) = (changed(o, i), changed(t, i));
        if (by_ours && next_to(t)) || (by_theirs && next_to(o)) {
            return None;
        }
        let old = b.sentences[i];
        for new in [o.sentences[i], t.sentences[i]] {
            if new != old
                && (b.sentences.contains(&new)
                    || !(same_but_blanks(old, new) || keeps_half_the_words(old, new))
                    || elsewhere.has(old)
                    || elsewhere.has(new))
            {
                return None;
            }
        }
        merged.push(match (by_ours, by_theirs) {
            (true, true) => merge_blanks(old, o.sentences[i], t.sentences[i])?,
            (true, false) => o.sentences[i].to_owned(),
            _ => t.sentences[i].to_owned(),
        });
    }
    let distinct: HashSet<&String> = merged.iter().collect();
    if distinct.len() != count {
        return None;
    }
    let line = merged.join(" ");
    // The result reads as the sentences it was made of.
    let read = Paragraph::read(&line)?;
    (is_plain(&line) && read.sentences == merged && read.stops == b.stops).then_some(line)
}

fn same_but_blanks(a: &str, b: &str) -> bool {
    a.split(' ')
        .flat_map(str::chars)
        .eq(b.split(' ').flat_map(str::chars))
}

/// How many times `text` has each word, in lower case.
fn count_words(text: &str) -> HashMap<String, usize> {
    let mut counts = HashMap::new();
    for word in text.split(|c: char| !c.is_alphanumeric()) {
        if !word.is_empty() {
            *counts.entry(word.to_lowercase()).or_default() += 1;
        }
    }
    counts
}

/// Less than half says that the sentence was replaced, or that others moved.
fn keeps_half_the_words(old: &str, new: &str) -> bool {
    let [old, new] = [old, new].map(count_words);
    let kept: usize = old
        .iter()
        .map(|(word, n)| new.get(word).map_or(0, |m| *n.min(m)))
        .sum();
    let longer = old.values().sum::<usize>().max(new.values().sum());
    kept * 2 >= longer
}

/// Did both sides add, or both remove, one word that says something? They may
/// have made the same change in two places.
fn both_count_a_word_the_same_way(base: &str, ours: &str, theirs: &str) -> bool {
    if same_but_blanks(base, ours) || same_but_blanks(base, theirs) {
        return false;
    }
    let [b, o, t] = [base, ours, theirs].map(count_words);
    let count = |words: &HashMap<String, usize>, word| words.get(word).copied().unwrap_or(0);
    b.keys().chain(o.keys()).any(|word| {
        let says_something = word.chars().filter(|c| c.is_alphabetic()).count() >= 4
            || word.contains(char::is_numeric);
        let by_ours = count(&o, word).cmp(&count(&b, word));
        says_something && by_ours.is_ne() && by_ours == count(&t, word).cmp(&count(&b, word))
    })
}

/// Merge a sentence that both sides changed, one of them only its blanks.
fn merge_blanks(base: &str, ours: &str, theirs: &str) -> Option<String> {
    if ours == theirs {
        return None;
    }
    let (spaced, other) = if same_but_blanks(base, ours) {
        (ours, theirs)
    } else if same_but_blanks(base, theirs) {
        (theirs, ours)
    } else {
        return None;
    };
    let [b, spaced, other] = [base, spaced, other].map(|s| s.split(' ').collect::<Vec<&str>>());
    let touched = changed_range(&b, &other);
    let mut result: Vec<&str> = Vec::with_capacity(other.len() + 2);
    let mut done = 0;
    for (old, new) in blank_edits(&b, &spaced)? {
        let old_words = b.get(old.clone())?;
        let new_words = spaced.get(new)?;
        let is_word = |w: &&str| w.chars().all(|c| c.is_alphanumeric() || ".,-".contains(c));
        if !old_words.iter().chain(new_words).all(is_word) {
            return None;
        }
        // At least one word that nobody changed stands between the two edits.
        let place = if old.end < touched.start {
            old
        } else if old.start > touched.end {
            let shift = |i: usize| (i + other.len()).checked_sub(b.len());
            shift(old.start)?..shift(old.end)?
        } else {
            return None;
        };
        if other.get(place.clone())? != old_words {
            return None;
        }
        result.extend(other.get(done..place.start)?);
        result.extend(new_words);
        done = place.end;
    }
    result.extend(other.get(done..)?);
    Some(result.join(" "))
}

/// The words of `base` that `side` may have changed, as widely as repeated words
/// allow: which `a` was dropped from `a a` can't be told, so it is both.
fn changed_range(base: &[&str], side: &[&str]) -> Range<usize> {
    let shorter = base.len().min(side.len());
    let same = |(x, y): &(&&str, &&str)| x == y;
    let prefix = base.iter().zip(side).take_while(same).count();
    let suffix = base
        .iter()
        .rev()
        .zip(side.iter().rev())
        .take_while(same)
        .count();
    prefix.min(shorter - suffix)..base.len() - suffix.min(shorter - prefix)
}

/// The smallest runs of words that differ between two texts that are the same
/// but for their blanks.
fn blank_edits(base: &[&str], side: &[&str]) -> Option<Vec<(Range<usize>, Range<usize>)>> {
    let mut edits = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < base.len() {
        let (from_i, from_j) = (i, j);
        let (mut len_i, mut len_j) = (base.get(i)?.len(), side.get(j)?.len());
        while len_i != len_j {
            if len_i < len_j {
                i += 1;
                len_i += base.get(i)?.len();
            } else {
                j += 1;
                len_j += side.get(j)?.len();
            }
        }
        i += 1;
        j += 1;
        if i - from_i > 1 || j - from_j > 1 {
            edits.push((from_i..i, from_j..j));
        }
    }
    (j == side.len()).then_some(edits)
}

/// Is every line in the result as often as the side that changed it has it? Not
/// when both sides changed how often a line is there, when both added a row, list
/// item or heading of one name, or when a side touched an `import` or `export`.
fn keeps_every_edit([base, ours, theirs]: [&str; 3], result: &str) -> bool {
    let mut counts: HashMap<&str, [usize; 4]> = HashMap::new();
    for (v, text) in [base, ours, theirs, result].into_iter().enumerate() {
        for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
            counts.entry(line).or_default()[v] += 1;
        }
    }
    let mut added: [HashSet<String>; 2] = Default::default();
    for (line, [b, o, t, r]) in counts {
        let want = if o == b { t } else { o };
        if (o != b && t != b) || r != want || (want != b && is_module_code(line)) {
            return false;
        }
        for (names, count) in added.iter_mut().zip([o, t]) {
            if count > b {
                names.extend(entry_name(line));
            }
        }
    }
    added[0].is_disjoint(&added[1])
}

/// The name of a table row, list item or heading: its text up to the first `|`,
/// `:` or dash, without markup.
fn entry_name(line: &str) -> Option<String> {
    let text = without_markers(line);
    let entry = text.trim_start_matches(['#', '|']);
    if entry.len() == line.len() {
        return None;
    }
    let ends = ["|", ":", " - ", "–", "—"];
    let end = ends.iter().filter_map(|e| entry.find(e)).min();
    let name = entry.get(..end.unwrap_or(entry.len()))?;
    let markup = |c: char| c.is_whitespace() || "*_`[]".contains(c);
    Some(name.trim_matches(markup).to_lowercase())
}
