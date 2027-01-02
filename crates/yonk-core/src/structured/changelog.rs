//! Merge for changelogs (`CHANGELOG.md`, `CHANGES.rst`, `History.md`,
//! `NEWS`, ...), in the spirit of gnulib's `git-merge-changelog`.
//!
//! The typical changelog conflict is two branches each adding entries at the
//! top of the same section: the line merge sees two insertions at the same
//! place and gives up. Here such conflicts keep both insertions, ours first,
//! then theirs (the order a person resolving it by hand usually picks). Three
//! steps, each only used when the one before leaves a conflict:
//!
//! 1. **Union of parallel insertions.** Every conflict of the line merge in
//!    which *both* sides purely inserted lines at the same place, and the two
//!    insertions share no line with a letter or digit in it, keeps both
//!    insertions. (So the same release heading or the same entry added on
//!    both sides is still a conflict, never written twice.) Where the two
//!    insertions end with different numbers of blank lines and the file's
//!    separator follows them, both keep the smaller count, so one side's
//!    extra blank line before the next section is not doubled up. With no
//!    blank line after them, each keeps at most as many blank lines as the
//!    file puts between its releases below the conflict.
//! 2. **Section merge.** Each version is cut into sections at its headings
//!    (Markdown `#` headings, or Markdown setext and reStructuredText
//!    underlined and overlined titles), each keyed by the titles of the
//!    headings above it (`Changelog / [Unreleased] / Fixed`). Sections are
//!    then merged by key, as a 3-way merge: a section changed, added or
//!    removed on one side only takes that side; a section changed on both
//!    sides is merged line by line with step 1, and sections that only one
//!    side added go where that side put them (theirs after ours at the same
//!    place). Both sides adding the same section is only merged when its
//!    title has no digit in it (`Unreleased`, `Bug fixes`: entries are
//!    unioned); the same release (`1.3.0`) added twice is a conflict. This
//!    resolves the conflicts that the line diff makes up when it lines up
//!    the wrong release headings (long-lived release branches, a release cut
//!    on one side), while edits to the same entry still conflict.
//! 3. **Link references.** A [Keep a Changelog] file ends with a block of
//!    link reference definitions (`[Unreleased]: .../compare/v1.1.0...HEAD`,
//!    `[1.1.0]: ...`), which both sides edit when one cuts a release and the
//!    other adds or fixes a link. When every version ends with such a block,
//!    it is cut off and merged by label (case-insensitive, as Markdown does):
//!    a label added, changed or removed on one side takes that side, labels
//!    only theirs added go before the next label of theirs (after ours at the
//!    same place), and the same label changed differently on both sides (two
//!    releases cut in parallel both moving `[Unreleased]`) is a conflict. The
//!    text above the block is merged with steps 1 and 2. A reStructuredText
//!    changelog (`CHANGES.rst`) that ends with hyperlink targets
//!    (`.. _1.0.0: https://...`) gets the same merge: each target is keyed by
//!    its reference name, case-folded with whitespace collapsed, as docutils
//!    matches names.
//!
//! [Keep a Changelog]: https://keepachangelog.com/
//!
//! The lines of a clean result are not counted here (`line_counts` does that for
//! the other formats). A release moves the entries under `Unreleased` below its
//! own heading: where one side did that and the other side cut them, they are
//! deleted lines that are rightly there (Loki's 1.4.0).
//!
//! **Which side first.** Ours first is the default: on the public benchmark
//! it is what the person who merged wrote in most repos (click, express).
//! Other repos have no habit: typeorm picks either, about half and half (15
//! merges ours first, 11 theirs first; yonk-a3ln, `docs/BENCHMARK.md`). The
//! three versions can't tell the two apart: in the same repo, with the same
//! shape of change, people pick either order (yonk-slg.66). So the order is
//! the caller's choice: [`with_side_order`] runs a merge with
//! [`SideOrder::TheirsFirst`], which merges with the sides swapped. Both
//! orders keep the same entries and conflict on the same inputs; only the
//! order of what both sides added at the same place differs.
//!
//! **Releases go newest first.** Where both sides add whole new releases at
//! the same place (two releases cut in parallel, `## 0.2.0` against
//! `## 0.1.1`), the higher version goes first under either side order, as
//! people wrote it in every such merge on the benchmark (typeorm 10 of 10,
//! jinja, werkzeug; yonk-c0tl). Only when every release heading of both
//! insertions parses as a version (`## 8.2.2`, `Version 3.1.0`, `[1.2.0] -
//! date`) and one side's are all higher; otherwise the side order decides
//! as above.
//! The link reference definitions both sides added at the same place
//! (`[2.0.0]: ...` against `[1.1.1]: ...`) are ordered the same way, unless
//! a release link around them shows the block lists the oldest first
//! (yonk-6gcb).
//! The same holds at the end of the file, where no shared section follows
//! the new releases, unless the release above them is lower than or equal
//! to a new one: a changelog listing the oldest first keeps the side order
//! (yonk-uo6b). A side that also added a subsection under the release above
//! (`### Fixed` under `[Unreleased]`) keeps it there: ours' subsections,
//! then theirs', then the releases. Each placed section is read back, and
//! the merge is [`Structured::Unsupported`] when any is under another
//! heading than the one it was put under.
//! This only orders: the same lines are kept.
//!
//! Anything left over (an entry edited on both sides, a section edited on
//! one side and removed on the other, sections reordered, a section title
//! used twice, both sides renaming the same section, a link label changed
//! differently on both sides or reordered) makes the whole file
//! [`Structured::Unsupported`], and the caller's line merge writes it as git
//! would. So a changelog never merges worse than with git.

use super::Structured;
use crate::line::{self, ConflictStyle, Labels};
use std::borrow::Cow;
use std::cell::Cell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// Marker length used internally to find conflicts in the line merge's
/// output: long enough that no real changelog line starts with it (checked).
const MARKER: usize = 41;

/// `.gitattributes` patterns that route changelogs to `yonk merge`, matched
/// by file name at any depth. Names these match that [`is_changelog_name`]
/// rejects (`history.py`) simply get yonk's usual merge.
pub const ATTR_PATTERNS: &[&str] = &[
    "CHANGELOG*",
    "Changelog*",
    "changelog*",
    "CHANGES*",
    "Changes*",
    "changes*",
    "HISTORY*",
    "History*",
    "history*",
    "NEWS*",
    "News*",
    "news*",
];

/// Does a file name look like a changelog? `CHANGELOG`, `CHANGES`,
/// `HISTORY` or `NEWS` in any case, optionally followed by `-`, `_` or `.`
/// and more (`CHANGELOG-1.x.md`), with no extension or a text one (`.md`,
/// `.markdown`, `.rst`, `.txt`).
pub fn is_changelog_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let (stem, ext) = match lower.rsplit_once('.') {
        Some((s, e)) => (s, e),
        None => (lower.as_str(), ""),
    };
    if !matches!(ext, "" | "md" | "rst" | "txt" | "markdown") {
        return false;
    }
    ["changelog", "changes", "history", "news"].iter().any(|w| {
        stem.strip_prefix(w)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(['-', '_', '.']))
    })
}

/// Merge three versions of a changelog with the default line diff (Myers,
/// as `git merge-file`). See the module docs and [`merge_with`].
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    merge_with(base, ours, theirs, line::DiffAlgorithm::default())
}

/// Where both sides added entries (or sections) at the same place, whose
/// go first. See the module docs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SideOrder {
    /// Ours, then theirs: the default.
    #[default]
    OursFirst,
    /// Theirs, then ours.
    TheirsFirst,
}

thread_local! {
    static SIDE_ORDER: Cell<SideOrder> = const { Cell::new(SideOrder::OursFirst) };
}

/// The order the changelog merges on this thread use.
pub fn side_order() -> SideOrder {
    SIDE_ORDER.with(Cell::get)
}

/// Run `f` (a changelog merge, or a whole file merge such as
/// [`crate::merge::merge_files_report`]) with `order` deciding whose entries
/// go first where both sides added at the same place. Per thread, and
/// restored when `f` returns or unwinds, so scopes nest.
pub fn with_side_order<R>(order: SideOrder, f: impl FnOnce() -> R) -> R {
    /// Puts the outer order back, also on unwind.
    struct Restore(SideOrder);
    impl Drop for Restore {
        fn drop(&mut self) {
            SIDE_ORDER.with(|o| o.set(self.0));
        }
    }
    let _restore = Restore(SIDE_ORDER.with(|o| o.replace(order)));
    f()
}

/// Merge three versions of a changelog, lining them up with the caller's
/// line diff (`git merge` runs histogram, `git merge-file` Myers). The
/// conflicts unioned here are then the very ones the caller's own line merge
/// reports, and a file that merges cleanly under that diff is left to it.
/// Under [`SideOrder::TheirsFirst`] ([`with_side_order`]) the sides are
/// swapped: every step treats ours and theirs alike except for the order of
/// what both added at the same place, so the swap changes only that order.
pub fn merge_with(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    match side_order() {
        SideOrder::OursFirst => merge_ours_first(base, ours, theirs, diff_algorithm),
        SideOrder::TheirsFirst => merge_ours_first(base, theirs, ours, diff_algorithm),
    }
}

/// [`merge_with`] under [`SideOrder::OursFirst`].
fn merge_ours_first(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> Structured {
    // A side without a final newline would glue its last line to the next.
    if [base, ours, theirs]
        .iter()
        .any(|s| !s.is_empty() && !s.ends_with('\n'))
    {
        return Structured::Unsupported;
    }
    let marks = marks();
    if [base, ours, theirs].iter().any(|s| {
        s.lines()
            .any(|l| marks.iter().any(|m| l.starts_with(m.as_str())))
    }) {
        return Structured::Unsupported;
    }
    let lm = diff3(base, ours, theirs, diff_algorithm);
    if lm.is_clean() {
        // Nothing to union: the caller's own line merge gives the same text
        // and reports it as the line merge it is.
        return Structured::Unsupported;
    }
    // A release inserted before the reference block can move the links
    // into a different section. Merging those sections independently can
    // resurrect a deleted link or hide conflicting URL changes.
    if [ours, theirs].iter().any(|side| {
        !base
            .lines()
            .filter_map(atx)
            .eq(side.lines().filter_map(atx))
    }) && split_link_refs(base).is_some()
    {
        return merge_link_refs(base, ours, theirs, &marks, diff_algorithm)
            .map_or(Structured::Unsupported, Structured::Clean);
    }
    if let Some(text) = union_insertions(&lm.text, &marks) {
        return Structured::Clean(text);
    }
    if let Some(text) = merge_sections(base, ours, theirs, &marks, diff_algorithm) {
        return Structured::Clean(text);
    }
    match merge_link_refs(base, ours, theirs, &marks, diff_algorithm) {
        Some(text) => Structured::Clean(text),
        None => Structured::Unsupported,
    }
}

fn marks() -> [String; 4] {
    ['<', '|', '=', '>'].map(|c| c.to_string().repeat(MARKER))
}

/// The line merge, in diff3 style with internal markers and no labels.
fn diff3(
    base: &str,
    ours: &str,
    theirs: &str,
    diff_algorithm: line::DiffAlgorithm,
) -> line::LineMerge {
    let opts = line::MergeOptions {
        style: ConflictStyle::Diff3,
        marker_size: MARKER,
        diff_algorithm,
        // Ignored by the diff3 style, as in git; the default keeps the struct
        // literal compiling as options are added.
        ..line::MergeOptions::default()
    };
    let labels = Labels {
        ours: String::new(),
        base: String::new(),
        theirs: String::new(),
    };
    line::merge_lines_with_options(base, ours, theirs, &labels, &opts)
}

/// The line merge with step 1 applied: `None` while a conflict is left.
fn merge_text(
    base: &str,
    ours: &str,
    theirs: &str,
    marks: &[String; 4],
    alg: line::DiffAlgorithm,
) -> Option<String> {
    let lm = diff3(base, ours, theirs, alg);
    if lm.is_clean() {
        Some(lm.text)
    } else {
        union_insertions(&lm.text, marks)
    }
}

/// Resolve every conflict in `text` (diff3 output with [`MARKER`]-long
/// markers) whose two sides are pure insertions sharing no text line, ours
/// then theirs. `None` if any other conflict is left.
fn union_insertions(text: &str, marks: &[String; 4]) -> Option<String> {
    #[derive(PartialEq)]
    enum At {
        Outside,
        Ours,
        Base,
        Theirs,
    }
    let is_mark = |l: &str, i: usize| l.trim_end_matches(['\n', '\r']) == marks[i];
    let is_blank = |l: &str| bare(l).trim().is_empty();
    let mut out = String::with_capacity(text.len());
    let (mut o, mut b, mut t) = (Vec::new(), Vec::new(), Vec::new());
    let mut at = At::Outside;
    let lines = split(text);
    for (i, &l) in lines.iter().enumerate() {
        match at {
            At::Outside if is_mark(l, 0) => at = At::Ours,
            At::Outside => out.push_str(l),
            At::Ours if is_mark(l, 1) => at = At::Base,
            At::Ours => o.push(l),
            At::Base if is_mark(l, 2) => at = At::Theirs,
            At::Base => b.push(l),
            At::Theirs if is_mark(l, 3) => {
                if !b.is_empty()
                    || o.is_empty()
                    || t.is_empty()
                    || shares_text(&o, &t)
                    || shares_release(&o, &t)
                    || lead_then_release(&o)
                    || lead_then_release(&t)
                {
                    // A subsection and a release in one insertion: step 2
                    // keeps each lead under the release above (yonk-uo6b).
                    return None;
                }
                // The two insertions end with different numbers of blank
                // lines on top of the file's separator after the conflict
                // (yonk-4ywu): one side also changed that separator. Keep
                // the smaller count on both, so the union does not double
                // up blank lines.
                if lines.get(i + 1).is_some_and(|l| is_blank(l)) {
                    trim_blank_tails(&mut o, &mut t, is_blank);
                } else if let Some(gap) = release_gap(&lines[i + 1..], marks) {
                    // No blank line after the conflict: each insertion's
                    // blank lines are its whole separator. Where they
                    // differ, the file's own separator below decides
                    // (yonk-lxlb).
                    trim_blank_tails_to(&mut o, &mut t, gap, is_blank);
                }
                // Two new releases at the same place: the higher version
                // goes first, whatever the side order (yonk-c0tl). The rule
                // treats the sides alike, so both orders agree here.
                // Their link reference definitions too (yonk-6gcb).
                if theirs_releases_newer(&o, &t)
                    || theirs_links_newer(
                        &o,
                        &t,
                        out.split_inclusive('\n').next_back(),
                        lines.get(i + 1).copied(),
                    )
                {
                    std::mem::swap(&mut o, &mut t);
                }
                o.iter().for_each(|l| out.push_str(l));
                // Two new sections at the same place (two releases cut in
                // parallel): the line diff lines up the blank lines that
                // end each one with the base's blank lines after the
                // conflict, so neither insertion carries its separator.
                // Put the file's own separator there, the blank lines that
                // follow the conflict, so theirs' heading does not run on
                // from ours' last entry (flask 864875099762, yonk-lp0e).
                let theirs_is_section = headings(&t).first().is_some_and(|h| h.line == 0);
                if theirs_is_section && o.last().is_some_and(|l| !is_blank(l)) {
                    lines[i + 1..]
                        .iter()
                        .take_while(|l| is_blank(l))
                        .for_each(|l| out.push_str(l));
                }
                t.iter().for_each(|l| out.push_str(l));
                o.clear();
                t.clear();
                at = At::Outside;
            }
            At::Theirs => t.push(l),
        }
    }
    (at == At::Outside).then_some(out)
}

/// Does an insertion start with a Markdown heading and later have a
/// shallower one (`### Fixed` then `## 1.2.0`)? Appended after or before
/// another insertion, its subsection would land under the wrong release.
fn lead_then_release(lines: &[&str]) -> bool {
    let hs = headings(lines);
    match hs.first().map(|h| h.style) {
        Some(Style::Atx(f)) => hs.iter().any(|h| matches!(h.style, Style::Atx(n) if n < f)),
        _ => false,
    }
}

/// Where both sides inserted at the same place, the conflict is followed by
/// blank lines (the file's separator before the next section, which the
/// line diff lined up with the base's) and the two insertions end with
/// different numbers of blank lines, cut the longer run down to the shorter
/// one (yonk-4ywu).
///
/// Blank lines ending such an insertion are separator that side added on
/// top of the file's, so a difference there is one side changing the
/// separator, not an entry. Kept as is, the union writes ours' extra blank
/// lines between the two insertions, or theirs' on top of the separator
/// below them. In the real merge the person kept the smaller count, the
/// one closer to the base: click `b2f26437c762` (8.2.2 entries, one side
/// moving to two blank lines before `Version 8.2.1`, the merge keeping
/// one). With no blank line after the conflict, each insertion's blank
/// lines are its whole separator, and [`trim_blank_tails_to`] decides by
/// the file's own separator instead (jinja `13cc9f410c3c`, werkzeug
/// `6f461e948551`). The caller only trims here when a blank line follows,
/// so the separator never goes away.
/// The rule treats the sides alike, so both side orders keep the same
/// lines. Only blank lines are dropped, never an entry.
fn trim_blank_tails(o: &mut Vec<&str>, t: &mut Vec<&str>, is_blank: impl Fn(&str) -> bool) {
    let tail = |v: &[&str]| v.iter().rev().take_while(|l| is_blank(l)).count();
    // A side made only of blank lines keeps them: nothing to separate.
    let (to, tt) = (tail(o), tail(t));
    if to == tt || to == o.len() || tt == t.len() {
        return;
    }
    let keep = to.min(tt);
    o.truncate(o.len() - (to - keep));
    t.truncate(t.len() - (tt - keep));
}

/// The file's own separator below a conflict with no blank line after it:
/// where the conflict is followed by a heading, the number of blank lines
/// before the next heading of the same style (the gap between the first two
/// releases below the conflict, as the base has it). `None` when that is
/// not known: no heading right after the conflict, no second one before the
/// next conflict or the end, or no blank line between them.
fn release_gap(rest: &[&str], marks: &[String; 4]) -> Option<usize> {
    let end = rest
        .iter()
        .position(|l| bare(l) == marks[0])
        .unwrap_or(rest.len());
    let rest = &rest[..end];
    let hs = headings(rest);
    let first = hs.first().filter(|h| h.line == 0)?;
    let next = hs[1..].iter().find(|h| h.style == first.style)?;
    let gap = rest[..next.line]
        .iter()
        .rev()
        .take_while(|l| bare(l).trim().is_empty())
        .count();
    (gap > 0).then_some(gap)
}

/// Where both sides inserted at the same place, no blank line follows the
/// conflict, and the two insertions end with different numbers of blank
/// lines, cut each run longer than the file's own separator `gap` (see
/// [`release_gap`]) down to it (yonk-lxlb).
///
/// With nothing after the conflict, each insertion's blank lines are its
/// whole separator: ours' between the two insertions, theirs' before the
/// next section. Two real merges of two releases cut in parallel, one side
/// with two blank lines below its release and the other with one, went two
/// ways, and the file's own separator below tells them apart: jinja
/// `13cc9f410c3c` (two blank lines between releases) kept two and one,
/// werkzeug `6f461e948551` (one blank line) kept one in both places. So a
/// side keeps its own count up to the file's, never more; no blank line is
/// added, so a side with fewer keeps its own. Where the file's separator
/// is not known, each side keeps its own, as before. The rule treats the
/// sides alike, and only blank lines are dropped, never an entry.
fn trim_blank_tails_to<'a>(
    o: &mut Vec<&'a str>,
    t: &mut Vec<&'a str>,
    gap: usize,
    is_blank: impl Fn(&str) -> bool,
) {
    let tail = |v: &[&str]| v.iter().rev().take_while(|l| is_blank(l)).count();
    let (to, tt) = (tail(o), tail(t));
    // A side made only of blank lines keeps them: nothing to separate.
    if to == tt || to == o.len() || tt == t.len() {
        return;
    }
    for (v, n) in [(o, to), (t, tt)] {
        if n > gap {
            v.truncate(v.len() - (n - gap));
        }
    }
}

/// Do the two insertions share a line with a letter or digit in it?
fn shares_text(o: &[&str], t: &[&str]) -> bool {
    let key = |l: &&str| l.trim().to_owned();
    let has_text = |l: &&&str| l.chars().any(char::is_alphanumeric);
    let ours: HashSet<String> = o.iter().filter(has_text).map(key).collect();
    t.iter().filter(has_text).any(|l| ours.contains(&key(l)))
}

/// Do the two insertions have headings for the same release
/// (`## [1.2.0] - 2024-03-01` and `## [1.2.0]`)?
fn shares_release(o: &[&str], t: &[&str]) -> bool {
    let versions = |lines: &[&str]| -> Vec<String> {
        headings(lines)
            .iter()
            .filter_map(|h| version(h.title).map(str::to_owned))
            .collect()
    };
    let ours = versions(o);
    !ours.is_empty() && versions(t).iter().any(|v| ours.contains(v))
}

/// A heading's kind; its level comes from [`Levels`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum Style {
    /// `## Title`, with the number of `#`.
    Atx(u8),
    /// `Title` over a line of one repeated punctuation character.
    Under(char),
    /// `Title` between two such lines.
    Over(char),
}

impl Style {
    fn lines(self) -> usize {
        match self {
            Style::Atx(_) => 1,
            Style::Under(_) => 2,
            Style::Over(_) => 3,
        }
    }
}

#[derive(Debug)]
struct Heading<'a> {
    /// Index of the heading's first line.
    line: usize,
    style: Style,
    title: &'a str,
}

fn split(s: &str) -> Vec<&str> {
    s.split_inclusive('\n').collect()
}

/// A line without its terminator.
fn bare(l: &str) -> &str {
    l.trim_end_matches(['\n', '\r'])
}

/// The character of a title adornment line (`=====`, `-----`, `~~~~~`):
/// at least three of one punctuation character.
fn adornment(l: &str) -> Option<char> {
    let l = bare(l).trim_end();
    let c = l.chars().next()?;
    (l.len() >= 3 && "=-~^*+#\"'`:._".contains(c) && l.chars().all(|x| x == c)).then_some(c)
}

/// `## Title` -> `(2, "Title")`.
fn atx(l: &str) -> Option<(u8, &str)> {
    let l = bare(l);
    let n = l.bytes().take_while(|&b| b == b'#').count();
    let rest = &l[n..];
    if n == 0 || n > 6 || !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
        return None;
    }
    Some((n as u8, rest.trim()))
}

/// Could this line be the text of an underlined title?
fn is_title(l: &str) -> bool {
    let l = bare(l);
    !l.trim().is_empty()
        && !l.starts_with([' ', '\t'])
        && adornment(l).is_none()
        && !["* ", "- ", "+ "].iter().any(|p| l.starts_with(p))
}

/// The headings of a version, outside fenced code blocks.
fn headings<'a>(lines: &[&'a str]) -> Vec<Heading<'a>> {
    let mut out = Vec::new();
    let mut fence = false;
    let mut i = 0;
    while i < lines.len() {
        let l = bare(lines[i]);
        let blank_before = i == 0 || bare(lines[i - 1]).trim().is_empty();
        i += 1;
        let t = l.trim_start();
        if t.starts_with("```") || t.starts_with("~~~") {
            fence = !fence;
            continue;
        }
        if fence {
            continue;
        }
        let start = i - 1;
        if let Some((n, title)) = atx(l) {
            out.push(Heading {
                line: start,
                style: Style::Atx(n),
                title,
            });
        } else if let Some(c) = adornment(l) {
            let (Some(title), Some(under)) = (lines.get(start + 1), lines.get(start + 2)) else {
                continue;
            };
            if blank_before
                && !bare(title).trim().is_empty()
                && adornment(title).is_none()
                && adornment(under) == Some(c)
            {
                out.push(Heading {
                    line: start,
                    style: Style::Over(c),
                    title: bare(title).trim(),
                });
                i += 2;
            }
        } else if blank_before && is_title(l) {
            if let Some(c) = lines.get(start + 1).and_then(|u| adornment(u)) {
                out.push(Heading {
                    line: start,
                    style: Style::Under(c),
                    title: l.trim(),
                });
                i += 1;
            }
        }
    }
    out
}

/// Heading levels shared by the three versions. When any version has
/// `#` headings, only those count (a `---` under a paragraph is more likely
/// a rule than a title); otherwise underlined and overlined styles get
/// levels in the order they first appear, as in reStructuredText.
struct Levels {
    atx: bool,
    order: Vec<Style>,
}

impl Levels {
    fn new(all: &[&[Heading]]) -> Self {
        let atx = all
            .iter()
            .any(|hs| hs.iter().any(|h| matches!(h.style, Style::Atx(_))));
        let mut order = Vec::new();
        for h in all.iter().flat_map(|hs| hs.iter()) {
            if !matches!(h.style, Style::Atx(_)) && !order.contains(&h.style) {
                order.push(h.style);
            }
        }
        Levels { atx, order }
    }

    fn level(&self, s: Style) -> Option<usize> {
        match s {
            Style::Atx(n) => Some(n as usize),
            _ if self.atx => None,
            _ => self.order.iter().position(|&o| o == s).map(|p| p + 1),
        }
    }
}

/// A heading with the text under it, up to the next heading.
struct Section<'a> {
    /// The titles of the enclosing headings and its own, joined by U+001F;
    /// empty for the text before the first heading.
    key: String,
    /// Its own title.
    title: &'a str,
    /// Whether its own title has a digit (a release, not `Unreleased`).
    versioned: bool,
    /// The heading lines.
    head: &'a str,
    /// The lines after the heading.
    body: &'a str,
    /// `head` and `body`.
    text: &'a str,
}

/// Cut `src` into sections. `None` when a key occurs twice.
fn sections<'a>(
    src: &'a str,
    lines: &[&'a str],
    heads: Vec<Heading<'a>>,
    levels: &Levels,
) -> Option<Vec<Section<'a>>> {
    let mut offsets = Vec::with_capacity(lines.len() + 1);
    let mut at = 0;
    for l in lines {
        offsets.push(at);
        at += l.len();
    }
    offsets.push(at);
    let heads: Vec<(usize, Heading)> = heads
        .into_iter()
        .filter_map(|h| Some((levels.level(h.style)?, h)))
        .collect();
    let mut out = Vec::with_capacity(heads.len() + 1);
    let first = heads.first().map_or(src.len(), |(_, h)| offsets[h.line]);
    out.push(Section {
        key: String::new(),
        title: "",
        versioned: false,
        head: "",
        body: &src[..first],
        text: &src[..first],
    });
    let mut stack: Vec<(usize, &str)> = Vec::new();
    for (i, (level, h)) in heads.iter().enumerate() {
        while stack.last().is_some_and(|&(l, _)| l >= *level) {
            stack.pop();
        }
        stack.push((*level, h.title));
        let start = offsets[h.line];
        let mid = offsets[h.line + h.style.lines()];
        let end = heads.get(i + 1).map_or(src.len(), |(_, n)| offsets[n.line]);
        let key = stack
            .iter()
            .map(|&(_, t)| t)
            .collect::<Vec<_>>()
            .join("\u{1f}");
        out.push(Section {
            key,
            title: h.title,
            versioned: h.title.chars().any(|c| c.is_ascii_digit()),
            head: &src[start..mid],
            body: &src[mid..end],
            text: &src[start..end],
        });
    }
    let mut seen = HashSet::with_capacity(out.len());
    out.iter()
        .all(|s| seen.insert(s.key.as_str()))
        .then_some(out)
}

/// Step 2 of the module docs: `None` on any conflict.
fn merge_sections(
    base: &str,
    ours: &str,
    theirs: &str,
    marks: &[String; 4],
    alg: line::DiffAlgorithm,
) -> Option<String> {
    let (lb, lo, lt) = (split(base), split(ours), split(theirs));
    let (hb, ho, ht) = (headings(&lb), headings(&lo), headings(&lt));
    let levels = Levels::new(&[&hb, &ho, &ht]);
    let (sb, so, st) = (
        sections(base, &lb, hb, &levels)?,
        sections(ours, &lo, ho, &levels)?,
        sections(theirs, &lt, ht, &levels)?,
    );
    let index = |v: &[Section]| -> HashMap<String, usize> {
        v.iter()
            .enumerate()
            .map(|(i, s)| (s.key.clone(), i))
            .collect()
    };
    let (ib, io, it) = (index(&sb), index(&so), index(&st));

    // The sections all three have must be in the same order in each.
    let common = |v: &[Section]| -> Vec<String> {
        v.iter()
            .filter(|s| {
                ib.contains_key(&s.key) && io.contains_key(&s.key) && it.contains_key(&s.key)
            })
            .map(|s| s.key.clone())
            .collect()
    };
    let cb = common(&sb);
    if cb != common(&so) || cb != common(&st) {
        return None;
    }
    // A section both sides removed while both added sections: likely both
    // renamed it (cut different releases from `Unreleased`).
    let gone = sb
        .iter()
        .any(|s| !io.contains_key(&s.key) && !it.contains_key(&s.key));
    let added = |v: &[Section]| v.iter().any(|s| !ib.contains_key(&s.key));
    if gone && added(&so) && added(&st) {
        return None;
    }
    // The same release added on both sides under different titles
    // (`4.0.0 / 2014-04-09` and `4.0.0 /`). The same title on both sides is
    // left to `both_added`.
    let versions = |v: &[Section<'_>], other: &HashMap<String, usize>| -> HashSet<String> {
        v.iter()
            .filter(|s| !ib.contains_key(&s.key) && !other.contains_key(&s.key))
            .filter_map(|s| version(s.title).map(str::to_owned))
            .collect()
    };
    if !versions(&so, &it).is_disjoint(&versions(&st, &io)) {
        return None;
    }

    // A new release includes its subsections. Identical heading text alone
    // must not let both_added union two independent releases under Added.
    for (i, section) in so.iter().enumerate() {
        if !section.versioned || ib.contains_key(&section.key) {
            continue;
        }
        if let Some(&j) = it.get(&section.key) {
            let prefix = format!("{}\u{1f}", section.key);
            let child = |s: &&Section<'_>| s.key.starts_with(&prefix);
            if !so[i + 1..]
                .iter()
                .take_while(child)
                .map(|s| s.text)
                .eq(st[j + 1..].iter().take_while(child).map(|s| s.text))
            {
                return None;
            }
        }
    }

    // Merge each section of ours, in ours' order.
    let mut out: Vec<(&str, Cow<str>)> = Vec::with_capacity(so.len() + st.len());
    for o in &so {
        let b = ib.get(&o.key).map(|&i| &sb[i]);
        let t = it.get(&o.key).map(|&i| &st[i]);
        let text: Cow<str> = match (b, t) {
            (Some(b), Some(t)) => {
                if o.text == b.text || o.text == t.text {
                    Cow::Borrowed(t.text)
                } else if t.text == b.text {
                    Cow::Borrowed(o.text)
                } else {
                    Cow::Owned(merge_text(b.text, o.text, t.text, marks, alg)?)
                }
            }
            // Removed by theirs: fine only if ours left it alone.
            (Some(b), None) if o.text == b.text => continue,
            (Some(_), None) => return None,
            (None, None) => Cow::Borrowed(o.text),
            (None, Some(t)) => both_added(o, t, marks, alg)?,
        };
        out.push((o.key.as_str(), text));
    }
    // Removed by ours: fine only if theirs left it alone.
    for t in &st {
        if let (Some(&b), None) = (ib.get(&t.key), io.get(&t.key)) {
            if sb[b].text != t.text {
                return None;
            }
        }
    }
    // Sections only theirs added go before the next section of theirs that
    // is in the result, so after any ours added at the same place.
    let mut pending: Vec<&Section> = Vec::new();
    for t in &st {
        if !ib.contains_key(&t.key) && !io.contains_key(&t.key) {
            pending.push(t);
        } else if !pending.is_empty() {
            if let Some(pos) = out.iter().position(|(k, _)| *k == t.key) {
                place(&mut out, pos, &mut pending, (&ib, &io, &it), &so, false);
            }
        }
    }
    if !pending.is_empty() {
        let pos = out.len();
        place(&mut out, pos, &mut pending, (&ib, &io, &it), &so, true);
    }
    separate(&mut out, &ib, &so, &st);
    // The result keeps theirs' order too.
    let in_out: HashSet<&str> = out.iter().map(|(k, _)| *k).collect();
    let theirs_order = st
        .iter()
        .map(|s| s.key.as_str())
        .filter(|k| in_out.contains(k));
    if !theirs_order.eq(out.iter().map(|(k, _)| *k).filter(|k| it.contains_key(*k))) {
        return None;
    }
    let mut text = String::with_capacity(ours.len() + theirs.len().saturating_sub(base.len()));
    out.iter().for_each(|(_, t)| text.push_str(t));
    // Read the result back: every section must be where it was put, under
    // the heading it was put under. Never a false clean merge (yonk-uo6b).
    let lr = split(&text);
    let hr = headings(&lr);
    let sr = sections(&text, &lr, hr, &levels)?;
    if !sr
        .iter()
        .map(|s| s.key.as_str())
        .eq(out.iter().map(|(k, _)| *k))
    {
        return None;
    }
    Some(text)
}

/// Where in `v` the releases start: everything before is a lead of new
/// subsections (and other non-release sections). `v.len()` when the run
/// does not end in whole releases.
fn split_lead(v: &[&Section]) -> usize {
    (0..v.len())
        .find(|&k| section_releases(&v[k..]).is_some())
        .unwrap_or(v.len())
}

/// The key without its last title.
fn parent_key(k: &str) -> &str {
    k.rsplit_once('\u{1f}').map_or("", |(p, _)| p)
}

/// The section indexes of base, ours and theirs, by key.
type Idx<'m> = (
    &'m HashMap<String, usize>,
    &'m HashMap<String, usize>,
    &'m HashMap<String, usize>,
);

/// Put the sections only theirs added (`pending`) into `out` at `pos`,
/// after the sections only ours added there: ours' lead (subsections under
/// the release above), theirs' lead, then the two runs of releases, theirs'
/// first when all higher (yonk-c0tl). At the end of the file (`eof`) that
/// needs the release above to be lower than the new ones, so a changelog
/// that lists the oldest first keeps the side order (yonk-uo6b).
fn place<'a>(
    out: &mut Vec<(&'a str, Cow<'a, str>)>,
    pos: usize,
    pending: &mut Vec<&'a Section<'a>>,
    (ib, io, it): Idx,
    so: &'a [Section<'a>],
    eof: bool,
) {
    let run = out[..pos]
        .iter()
        .rev()
        .take_while(|(k, _)| !ib.contains_key(*k) && !it.contains_key(*k))
        .count();
    let start = pos - run;
    let ours_run: Vec<&Section> = out[start..pos]
        .iter()
        .filter_map(|(k, _)| io.get(*k).map(|&i| &so[i]))
        .collect();
    let new = |s: &&'a Section<'a>| (s.key.as_str(), Cow::Borrowed(s.text));
    if ours_run.len() != run {
        let items: Vec<_> = pending.drain(..).map(|s| new(&s)).collect();
        out.splice(pos..pos, items);
        return;
    }
    let (ko, kt) = (split_lead(&ours_run), split_lead(pending));
    let theirs_first = match (
        section_releases(&ours_run[ko..]),
        section_releases(&pending[kt..]),
    ) {
        (Some((po, or)), Some((pt, tr))) if po == pt && all_newer(&tr, &or) => {
            // The nearest release above, at the same level.
            let above = out[..start]
                .iter()
                .rev()
                .find(|(k, _)| parent_key(k) == po)
                .and_then(|(k, _)| io.get(*k))
                .and_then(|&i| Release::parse(so[i].title));
            !eof || !above
                .is_some_and(|a| tr.iter().chain(&or).any(|r| a.cmp(r) != Ordering::Greater))
        }
        _ => false,
    };
    let mut ours_items: Vec<_> = out.drain(start..pos).collect();
    let rel_o = ours_items.split_off(ko);
    let mut theirs_items: Vec<_> = pending.drain(..).map(|s| new(&s)).collect();
    let rel_t = theirs_items.split_off(kt);
    let mut at = ours_items;
    at.extend(theirs_items);
    if theirs_first {
        at.extend(rel_t);
        at.extend(rel_o);
    } else {
        at.extend(rel_o);
        at.extend(rel_t);
    }
    out.splice(start..start, at);
}

/// A section that was last in its version has no blank line after it, or
/// fewer than the file uses. When something now follows it, add the blank
/// lines: as many as the nearest section of the base above it ends with,
/// at least one (yonk-uo6b).
fn separate(
    out: &mut [(&str, Cow<str>)],
    ib: &HashMap<String, usize>,
    so: &[Section],
    st: &[Section],
) {
    let blanks = |t: &str| {
        split(t)
            .iter()
            .rev()
            .take_while(|l| bare(l).trim().is_empty())
            .count()
    };
    let lasts: Vec<&str> = [so.last(), st.last()]
        .into_iter()
        .flatten()
        .map(|s| s.key.as_str())
        .collect();
    let mut want = 1;
    for i in 0..out.len().saturating_sub(1) {
        let (k, t) = (out[i].0, &out[i].1);
        let n = blanks(t);
        if ib.contains_key(k) && n > 0 {
            want = n;
        }
        if n == 0 && lasts.contains(&k) && t.ends_with('\n') && !t.is_empty() {
            let nl = if t.ends_with("\r\n") { "\r\n" } else { "\n" };
            let mut s = t.to_string();
            for _ in 0..want {
                s.push_str(nl);
            }
            out[i].1 = Cow::Owned(s);
        }
    }
}

/// A link reference definition (`[1.1.0]: https://...`) on one line.
struct LinkRef<'a> {
    /// The label, case-folded with its inner whitespace collapsed, as
    /// Markdown matches labels.
    key: String,
    /// The whole line, terminator included.
    line: &'a str,
}

/// The label of a one-line link reference definition: `[label]: dest`,
/// or a reStructuredText hyperlink target `.. _label: dest`, with no indent
/// and a destination.
fn link_ref_key(l: &str) -> Option<String> {
    if let Some(rest) = bare(l).strip_prefix(".. _") {
        return rst_target_key(rest);
    }
    let rest = bare(l).strip_prefix('[')?;
    let (label, dest) = rest.split_once("]:")?;
    if label.trim().is_empty() || label.contains(['[', ']']) || dest.trim().is_empty() {
        return None;
    }
    if !dest.is_empty() && !dest.starts_with([' ', '\t']) {
        return None;
    }
    Some(
        label
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// The reference name of a one-line reStructuredText hyperlink target, from
/// the text after `.. _`: `name: dest` or `` `name`: dest ``. Anonymous
/// targets (`.. __: dest`), escapes, and targets without a destination on
/// the same line (internal targets, or a URI continued on the next line) are
/// `None`.
fn rst_target_key(rest: &str) -> Option<String> {
    if rest.contains('\\') {
        return None;
    }
    let (label, dest) = match rest.strip_prefix('`') {
        Some(quoted) => {
            let (label, after) = quoted.split_once('`')?;
            (label, after.strip_prefix(':')?)
        }
        None => {
            // The name ends at the first colon followed by whitespace.
            let end = rest
                .match_indices(':')
                .map(|(i, _)| i)
                .find(|&i| rest[i + 1..].is_empty() || rest[i + 1..].starts_with([' ', '\t']))?;
            (&rest[..end], &rest[end + 1..])
        }
    };
    if label.trim().is_empty()
        || label.starts_with('_')
        || label.contains('`')
        || dest.trim().is_empty()
        || !dest.starts_with([' ', '\t'])
    {
        return None;
    }
    Some(
        label
            .split_whitespace()
            .map(str::to_lowercase)
            .collect::<Vec<_>>()
            .join(" "),
    )
}

/// A version cut at its closing block of link reference definitions.
struct RefSplit<'a> {
    /// Everything above the block, ending with a blank line (or empty).
    main: &'a str,
    refs: Vec<LinkRef<'a>>,
    /// Blank lines after the block.
    tail: &'a str,
}

/// Cut off the link reference definitions that end `src`, one per line and
/// after a blank line (a definition cannot interrupt a paragraph), outside
/// any code fence. `None` without such a block or with a label twice.
fn split_link_refs(src: &str) -> Option<RefSplit<'_>> {
    let lines = split(src);
    let blank = |l: &str| bare(l).trim().is_empty();
    let mut end = lines.len();
    while end > 0 && blank(lines[end - 1]) {
        end -= 1;
    }
    let mut start = end;
    let mut refs = Vec::new();
    while start > 0 {
        let Some(key) = link_ref_key(lines[start - 1]) else {
            break;
        };
        start -= 1;
        refs.push(LinkRef {
            key,
            line: lines[start],
        });
    }
    if refs.is_empty() || (start > 0 && !blank(lines[start - 1])) {
        return None;
    }
    refs.reverse();
    let main_len: usize = lines[..start].iter().map(|l| l.len()).sum();
    let refs_len: usize = refs.iter().map(|r| r.line.len()).sum();
    let main = &src[..main_len];
    let fences = lines[..start]
        .iter()
        .filter(|l| {
            let t = bare(l).trim_start();
            t.starts_with("```") || t.starts_with("~~~")
        })
        .count();
    let mut seen = HashSet::with_capacity(refs.len());
    if fences % 2 != 0 || !refs.iter().all(|r| seen.insert(r.key.as_str())) {
        return None;
    }
    Some(RefSplit {
        main,
        refs,
        tail: &src[main_len + refs_len..],
    })
}

/// Step 3 of the module docs: the text above the closing link reference
/// blocks merged with steps 1 and 2, the blocks merged by label. `None` on
/// any conflict, or when a version lacks the block.
fn merge_link_refs(
    base: &str,
    ours: &str,
    theirs: &str,
    marks: &[String; 4],
    alg: line::DiffAlgorithm,
) -> Option<String> {
    let (b, o, t) = (
        split_link_refs(base)?,
        split_link_refs(ours)?,
        split_link_refs(theirs)?,
    );
    // A label also defined above a block: which definition wins would
    // depend on where the merge puts things.
    let keys: HashSet<&str> = [&b, &o, &t]
        .iter()
        .flat_map(|v| v.refs.iter().map(|r| r.key.as_str()))
        .collect();
    if [&b, &o, &t].iter().any(|v| {
        v.main
            .split_inclusive('\n')
            .filter_map(link_ref_key)
            .any(|k| keys.contains(k.as_str()))
    }) {
        return None;
    }
    let tail = pick3(b.tail, o.tail, t.tail)?;
    let refs = merge_refs(&b.refs, &o.refs, &t.refs)?;
    let main = merge_text(b.main, o.main, t.main, marks, alg)
        .or_else(|| merge_sections(b.main, o.main, t.main, marks, alg))?;
    // The block must still follow a blank line, or it would join the
    // paragraph above it.
    let last = main.split_inclusive('\n').next_back();
    if last.is_some_and(|l| !bare(l).trim().is_empty()) {
        return None;
    }
    let mut text = main;
    refs.iter().for_each(|l| text.push_str(l));
    text.push_str(tail);
    Some(text)
}

/// The 3-way merge of one value: the side that changed it, or `None` when
/// both changed it differently.
fn pick3<'a>(b: &str, o: &'a str, t: &'a str) -> Option<&'a str> {
    if o == t || t == b {
        Some(o)
    } else if o == b {
        Some(t)
    } else {
        None
    }
}

/// Merge link reference definitions by label, as [`merge_sections`] merges
/// sections: ours' order, labels only theirs added before theirs' next
/// label. `None` when a label changed differently on both sides, changed on
/// one and removed on the other, or the labels changed order.
fn merge_refs<'k, 'a>(
    b: &'k [LinkRef<'a>],
    o: &'k [LinkRef<'a>],
    t: &'k [LinkRef<'a>],
) -> Option<Vec<&'a str>> {
    let index = |v: &'k [LinkRef<'a>]| -> HashMap<&'k str, &'a str> {
        v.iter().map(|r| (r.key.as_str(), r.line)).collect()
    };
    let (ib, io, it) = (index(b), index(o), index(t));
    let common = |v: &'k [LinkRef<'a>]| -> Vec<&'k str> {
        v.iter()
            .map(|r| r.key.as_str())
            .filter(|k| ib.contains_key(k) && io.contains_key(k) && it.contains_key(k))
            .collect()
    };
    let cb = common(b);
    if cb != common(o) || cb != common(t) {
        return None;
    }
    let mut out: Vec<(&'k str, &'a str)> = Vec::with_capacity(o.len() + t.len());
    for r in o {
        let line = match (ib.get(r.key.as_str()), it.get(r.key.as_str())) {
            (Some(bl), Some(tl)) => pick3(bl, r.line, tl)?,
            // Removed by theirs: fine only if ours left it alone.
            (Some(bl), None) if *bl == r.line => continue,
            (Some(_), None) => return None,
            (None, None) => r.line,
            (None, Some(tl)) if *tl == r.line => r.line,
            (None, Some(_)) => return None,
        };
        out.push((r.key.as_str(), line));
    }
    // Removed by ours: fine only if theirs left it alone.
    for r in t {
        if let (Some(bl), None) = (ib.get(r.key.as_str()), io.get(r.key.as_str())) {
            if *bl != r.line {
                return None;
            }
        }
    }
    let mut pending: Vec<(&'k str, &'a str)> = Vec::new();
    for r in t {
        let k = r.key.as_str();
        if !ib.contains_key(k) && !io.contains_key(k) {
            pending.push((k, r.line));
        } else if !pending.is_empty() {
            if let Some(pos) = out.iter().position(|(ok, _)| *ok == k) {
                let at = newer_refs_at(&out, pos, &pending, |k| {
                    !ib.contains_key(k) && !it.contains_key(k)
                });
                out.splice(at..at, pending.drain(..));
            }
        }
    }
    if !pending.is_empty() {
        let at = newer_refs_at(&out, out.len(), &pending, |k| {
            !ib.contains_key(k) && !it.contains_key(k)
        });
        out.splice(at..at, pending.drain(..));
    }
    // The result keeps theirs' order too.
    let in_out: HashSet<&str> = out.iter().map(|(k, _)| *k).collect();
    let theirs_order = t
        .iter()
        .map(|r| r.key.as_str())
        .filter(|k| in_out.contains(k));
    if !theirs_order.eq(out.iter().map(|(k, _)| *k).filter(|k| it.contains_key(k))) {
        return None;
    }
    Some(out.into_iter().map(|(_, l)| l).collect())
}

/// Where labels only theirs added (`new`) go in `out`, ours' merged labels,
/// when `pos` is the place theirs put them (yonk-6gcb). Just above `pos` may
/// sit a run of labels only ours added there (`ours_only`): theirs go above
/// that run when [`links_newest_first`] says so. Otherwise `pos`, the side
/// order. This only orders: the same lines are kept.
fn newer_refs_at(
    out: &[(&str, &str)],
    pos: usize,
    new: &[(&str, &str)],
    ours_only: impl Fn(&str) -> bool,
) -> usize {
    let start = pos
        - out[..pos]
            .iter()
            .rev()
            .take_while(|(k, _)| ours_only(k))
            .count();
    let new = releases(new.iter().map(|(k, _)| *k));
    let old = releases(out[start..pos].iter().map(|(k, _)| *k));
    let above = start.checked_sub(1).map(|i| out[i].0);
    let below = out.get(pos).map(|(k, _)| *k);
    if links_newest_first(new, old, above, below) {
        start
    } else {
        pos
    }
}

/// Should link reference definitions `new` go above `old`, both added at
/// the same place (yonk-6gcb)? Only when every label on both sides is a
/// [`Release`] and `new`'s are all higher, so the links list the newest
/// release first, as the headings do (yonk-c0tl). Not when the labels
/// around them (`above`, `below`) say the block is not newest first: a lower
/// release above, or a higher one below.
fn links_newest_first(
    new: Option<Vec<Release>>,
    old: Option<Vec<Release>>,
    above: Option<&str>,
    below: Option<&str>,
) -> bool {
    let (Some(new), Some(old)) = (new, old) else {
        return false;
    };
    if !all_newer(&new, &old) {
        return false;
    }
    let mut all = new.iter().chain(&old);
    let above = above
        .and_then(Release::parse)
        .is_some_and(|a| all.clone().any(|r| a.cmp(r) != Ordering::Greater));
    let below = below
        .and_then(Release::parse)
        .is_some_and(|b| all.any(|r| b.cmp(r) != Ordering::Less));
    !above && !below
}

/// The labels of an insertion made only of link reference definitions;
/// `None` for anything else.
fn link_keys(lines: &[&str]) -> Option<Vec<String>> {
    lines.iter().map(|l| link_ref_key(l)).collect()
}

/// Should theirs' insertion `t` go before ours' `o`, both only link
/// reference definitions, with the line above and below the conflict
/// (yonk-6gcb)? See [`links_newest_first`].
fn theirs_links_newer(o: &[&str], t: &[&str], above: Option<&str>, below: Option<&str>) -> bool {
    let (Some(ok), Some(tk)) = (link_keys(o), link_keys(t)) else {
        return false;
    };
    let (above, below) = (above.and_then(link_ref_key), below.and_then(link_ref_key));
    links_newest_first(
        releases(tk.iter().map(String::as_str)),
        releases(ok.iter().map(String::as_str)),
        above.as_deref(),
        below.as_deref(),
    )
}

/// Every label parsed as a [`Release`], or `None`.
fn releases<'k>(labels: impl Iterator<Item = &'k str>) -> Option<Vec<Release<'k>>> {
    labels.map(Release::parse).collect()
}

/// The version in a release title: from its first digit up to the next
/// character that is not a letter, digit, `.` or `-` (`## [1.3.0-rc.1] -
/// 2024-02-01` -> `1.3.0-rc.1`).
fn version(title: &str) -> Option<&str> {
    let start = title.find(|c: char| c.is_ascii_digit())?;
    let rest = &title[start..];
    let end = rest
        .find(|c: char| !(c.is_ascii_alphanumeric() || c == '.' || c == '-'))
        .unwrap_or(rest.len());
    Some(rest[..end].trim_end_matches(['.', '-']))
}

/// A release's version, parsed from a heading title to order releases
/// (yonk-c0tl): at least two dot-separated numbers (`8.2.2`, `1.2`), an
/// optional pre-release after a `-` (`1.3.0-rc.1`), as [`version`] finds them
/// in `## 8.2.2`, `Version 3.1.0` or `[1.2.0] - 2024-03-01`. `None` for
/// anything else (`Unreleased`, `2024-03-01`, `1.2.0rc1`, `3.x`), and the
/// merge then keeps the caller's side order.
#[derive(Debug, PartialEq, Eq)]
struct Release<'a> {
    core: Vec<u64>,
    pre: Option<&'a str>,
}

impl<'a> Release<'a> {
    fn parse(title: &'a str) -> Option<Release<'a>> {
        let v = version(title)?;
        let (core, pre) = match v.split_once('-') {
            Some((c, p)) => (c, Some(p)),
            None => (v, None),
        };
        let core: Vec<u64> = core
            .split('.')
            .map(|n| {
                (!n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
                    .then(|| n.parse().ok())
                    .flatten()
            })
            .collect::<Option<_>>()?;
        if core.len() < 2 || pre.is_some_and(|p| p.split('.').any(str::is_empty)) {
            return None;
        }
        Some(Release { core, pre })
    }

    /// Semver precedence; missing numbers count as 0 (`1.2` = `1.2.0`).
    fn cmp(&self, other: &Release) -> Ordering {
        let n = self.core.len().max(other.core.len());
        let at = |v: &[u64], i: usize| v.get(i).copied().unwrap_or(0);
        (0..n)
            .map(|i| at(&self.core, i).cmp(&at(&other.core, i)))
            .find(|o| o.is_ne())
            .unwrap_or_else(|| match (self.pre, other.pre) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => cmp_pre(a, b),
            })
    }
}

/// Semver pre-release precedence: identifier by identifier, numbers
/// numerically and below words, words in ASCII order, fewer identifiers
/// first.
fn cmp_pre(a: &str, b: &str) -> Ordering {
    let num = |s: &str| {
        s.bytes()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse::<u64>().ok())
            .flatten()
    };
    let (mut x, mut y) = (a.split('.'), b.split('.'));
    loop {
        let o = match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(p), Some(q)) => match (num(p), num(q)) {
                (Some(m), Some(n)) => m.cmp(&n),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => p.cmp(q),
            },
        };
        if o.is_ne() {
            return o;
        }
    }
}

/// Do the releases `newer` all come after the releases `older`? Both
/// non-empty, every version of `newer` higher than every one of `older`.
/// Equal or interleaved versions are not ordered: the side order decides.
fn all_newer(newer: &[Release], older: &[Release]) -> bool {
    !newer.is_empty()
        && !older.is_empty()
        && newer
            .iter()
            .all(|n| older.iter().all(|o| n.cmp(o) == Ordering::Greater))
}

/// The releases an insertion adds, when it is whole release sections: its
/// first non-blank line starts a heading whose title is a [`Release`], and
/// every other heading of that style is one too (no shallower `#` heading).
/// `None` for anything else, such as entries added under an existing
/// release.
fn inserted_releases<'a>(lines: &[&'a str]) -> Option<Vec<Release<'a>>> {
    let lead = lines
        .iter()
        .take_while(|l| bare(l).trim().is_empty())
        .count();
    let hs = headings(&lines[lead..]);
    let first = hs.first().filter(|h| h.line == 0)?;
    let mut out = Vec::new();
    for h in &hs {
        match (first.style, h.style) {
            (Style::Atx(f), Style::Atx(n)) if n < f => return None,
            (f, s) if f == s => out.push(Release::parse(h.title)?),
            _ => {}
        }
    }
    Some(out)
}

/// Should theirs' insertion `t` go before ours' `o` (yonk-c0tl)? Only when
/// both are whole new releases and theirs' are all higher: a changelog lists
/// the newest release first, whichever side cut it.
fn theirs_releases_newer(o: &[&str], t: &[&str]) -> bool {
    let Some(tr) = inserted_releases(t) else {
        return false;
    };
    inserted_releases(o).is_some_and(|or| all_newer(&tr, &or))
}

/// The releases in a run of sections that one side added at one place, when
/// the run is whole releases: each section a [`Release`] heading or one of
/// the subsections under it, the releases all siblings. With their parent's
/// key.
fn section_releases<'a, 's>(run: &[&'s Section<'a>]) -> Option<(&'s str, Vec<Release<'a>>)> {
    let parent = |k: &'s str| k.rsplit_once('\u{1f}').map_or("", |(p, _)| p);
    let first = run.first()?;
    let at = parent(&first.key);
    let mut head: &str = "";
    let mut out = Vec::new();
    for s in run {
        let under = !head.is_empty()
            && s.key
                .strip_prefix(head)
                .is_some_and(|r| r.starts_with('\u{1f}'));
        if under {
            continue;
        }
        if parent(&s.key) != at {
            return None;
        }
        out.push(Release::parse(s.title)?);
        head = &s.key;
    }
    Some((at, out))
}

/// A section both sides added: the same text, or, for an unversioned title
/// with the same heading lines, both bodies' entries (ours first).
fn both_added<'a>(
    o: &Section<'a>,
    t: &Section<'a>,
    marks: &[String; 4],
    alg: line::DiffAlgorithm,
) -> Option<Cow<'a, str>> {
    if o.text == t.text {
        return Some(Cow::Borrowed(o.text));
    }
    if o.versioned || o.head != t.head {
        return None;
    }
    // Blank lines both bodies start or end with separate the entries from
    // the heading and the next section: keep them once, around both sets of
    // entries.
    let blank = |l: &&str| l.trim().is_empty();
    let lead = |s: &str| {
        s.split_inclusive('\n')
            .take_while(blank)
            .map(str::len)
            .sum::<usize>()
    };
    let trail = |s: &str| {
        s.split_inclusive('\n')
            .rev()
            .take_while(blank)
            .map(str::len)
            .sum::<usize>()
    };
    let (head, ob) = o.body.split_at(lead(o.body));
    let (ob, tail) = ob.split_at(ob.len() - trail(ob));
    let (thead, tb) = t.body.split_at(lead(t.body));
    let (tb, ttail) = tb.split_at(tb.len() - trail(tb));
    if (head, tail) != (thead, ttail) {
        return None;
    }
    let body = merge_text("", ob, tb, marks, alg)?;
    Some(Cow::Owned(format!("{}{head}{body}{tail}", o.head)))
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    const BASE: &str = "\
unreleased
==========

  * Fix a

1.0.0 / 2024-01-01
==================

  * Initial
";

    #[test]
    fn competing_releases_with_added_subsections() {
        let base = "## [Unreleased]\n\n";
        let ours = format!("{base}## [9.0.0]\n\n### Added\n\n- a\n");
        let theirs = ours.replace("- a", "- b");
        assert!(matches!(
            merge(base, &ours, &theirs),
            Structured::Unsupported
        ));
    }

    #[test]
    fn release_does_not_restore_deleted_links() {
        let ours = "## [Unreleased]\n\n";
        let base = format!("{ours}[Unreleased]: https://x.test/0\n");
        let theirs = format!(
            "{ours}## [9.0.0]\n\n[Unreleased]: https://x.test/0\n[9.0.0]: https://x.test/1\n"
        );
        assert!(matches!(
            merge(&base, ours, &theirs),
            Structured::Unsupported
        ));
    }

    #[test]
    fn names() {
        for n in [
            "CHANGELOG.md",
            "History.md",
            "CHANGES.rst",
            "changes.md",
            "NEWS",
            "HISTORY.txt",
        ] {
            assert!(is_changelog_name(n), "{n}");
        }
        for n in [
            "CHANGELOG-1.x.md",
            "HISTORY",
            "news.txt",
            "Changes.markdown",
            "changelog_old.rst",
        ] {
            assert!(is_changelog_name(n), "{n}");
        }
        for n in [
            "history.py",
            "README.md",
            "changelog.json",
            "CHANGELOGS.md",
            "newsletter.md",
            "changes.go",
        ] {
            assert!(!is_changelog_name(n), "{n}");
        }
    }

    #[test]
    fn attr_patterns_cover_the_names() {
        for p in ATTR_PATTERNS {
            assert!(p.ends_with('*'), "{p}");
            for ext in ["", ".md", ".rst", "-2.x.md"] {
                let name = p.replace('*', ext);
                assert!(is_changelog_name(&name), "{name}");
            }
        }
    }

    fn keys(src: &str) -> Vec<String> {
        let lines = split(src);
        let heads = headings(&lines);
        let levels = Levels::new(&[&heads]);
        let secs = sections(src, &lines, heads, &levels).unwrap();
        // The sections cover the text exactly.
        assert_eq!(secs.iter().map(|s| s.text).collect::<String>(), src);
        for s in &secs {
            assert_eq!(format!("{}{}", s.head, s.body), s.text);
        }
        secs.into_iter()
            .map(|s| s.key.replace('\u{1f}', " / "))
            .collect()
    }

    #[test]
    fn sections_by_heading_style() {
        // Markdown `#` headings; `#` in a code fence is not a heading.
        let md = "# Changelog\n\n## [Unreleased]\n\n### Added\n\n- a\n```sh\n# not a heading\n```\n\n### Fixed\n\n- b\n\n## [1.0.0] - 2024-01-01\n\n### Added\n\n- c\n";
        assert_eq!(
            keys(md),
            [
                "",
                "Changelog",
                "Changelog / [Unreleased]",
                "Changelog / [Unreleased] / Added",
                "Changelog / [Unreleased] / Fixed",
                "Changelog / [1.0.0] - 2024-01-01",
                "Changelog / [1.0.0] - 2024-01-01 / Added",
            ]
        );
        // reStructuredText: levels in order of first appearance, overlines
        // distinct from underlines.
        let rst = ".. currentmodule:: x\n\n=======\nChanges\n=======\n\nVersion 2.0\n-----------\n\nBugs\n~~~~\n\n-   a\n\nVersion 1.0\n-----------\n\n-   b\n";
        assert_eq!(
            keys(rst),
            [
                "",
                "Changes",
                "Changes / Version 2.0",
                "Changes / Version 2.0 / Bugs",
                "Changes / Version 1.0"
            ]
        );
        // Setext titles need a blank line (or the start) before them; list
        // items are not titles.
        let setext = "unreleased\n==========\n\n  * a\n\n1.0.0 / 2024-01-01\n==================\n\n* item\n----\ntext\n-----\n";
        assert_eq!(keys(setext), ["", "unreleased", "1.0.0 / 2024-01-01"]);
    }

    #[test]
    fn versions_in_titles() {
        for (title, want) in [
            ("[1.3.0-rc.1] - 2024-02-01", Some("1.3.0-rc.1")),
            ("4.0.0 / 2014-04-09", Some("4.0.0")),
            ("4.0.0 /", Some("4.0.0")),
            ("Version 8.1.0", Some("8.1.0")),
            ("v2.0.", Some("2.0")),
            ("Unreleased", None),
        ] {
            assert_eq!(version(title), want, "{title}");
        }
    }

    const MD: &str = "# Changelog\n\n## [Unreleased]\n\n### Added\n\n- a\n\n## [1.1.0] - 2024-02-01\n\n- b\n\n## [1.0.0] - 2024-01-01\n\n- c\n";

    fn sec(base: &str, ours: &str, theirs: &str) -> Option<String> {
        merge_sections(base, ours, theirs, &marks(), line::DiffAlgorithm::default())
    }

    #[test]
    fn section_merge_takes_each_sides_sections() {
        // Different sections edited on each side.
        let ours = MD.replace("- a\n", "- a\n- a2\n");
        let theirs = MD.replace("- c\n", "- c (fixed)\n");
        let want = ours.replace("- c\n", "- c (fixed)\n");
        assert_eq!(sec(MD, &ours, &theirs), Some(want));
        // A release added on each side at the top: ours first.
        let ours = MD.replace(
            "## [Unreleased]\n\n### Added\n\n- a\n\n",
            "## [Unreleased]\n\n### Added\n\n- a\n\n## [2.0.0]\n\n- x\n\n",
        );
        let theirs = MD.replace(
            "## [Unreleased]\n\n### Added\n\n- a\n\n",
            "## [Unreleased]\n\n### Added\n\n- a\n\n## [1.2.0]\n\n- y\n\n",
        );
        let want = MD.replace(
            "## [Unreleased]\n\n### Added\n\n- a\n\n",
            "## [Unreleased]\n\n### Added\n\n- a\n\n## [2.0.0]\n\n- x\n\n## [1.2.0]\n\n- y\n\n",
        );
        assert_eq!(sec(MD, &ours, &theirs), Some(want));
        // A release cut on one side (renamed, new empty Unreleased), an
        // older release edited on the other.
        let ours = MD.replace(
            "## [Unreleased]\n\n",
            "## [Unreleased]\n\n## [1.2.0] - 2024-03-01\n\n",
        );
        let theirs = MD.replace("- b\n", "- b, really\n");
        let want = ours.replace("- b\n", "- b, really\n");
        assert_eq!(sec(MD, &ours, &theirs), Some(want));
        // Both add the same unversioned subsection: entries unioned.
        let ours = MD.replace("- a\n\n", "- a\n\n### Fixed\n\n- f1\n\n");
        let theirs = MD.replace("- a\n\n", "- a\n\n### Fixed\n\n- f2\n\n");
        let want = MD.replace("- a\n\n", "- a\n\n### Fixed\n\n- f1\n- f2\n\n");
        assert_eq!(sec(MD, &ours, &theirs), Some(want));
    }

    #[test]
    fn section_merge_conflicts() {
        let cases: Vec<(&str, String, String)> = vec![
            (
                "the same entry edited on both sides",
                MD.replace("- b\n", "- b1\n"),
                MD.replace("- b\n", "- b2\n"),
            ),
            (
                "edited on one side, removed on the other",
                MD.replace("- c\n", "- c1\n"),
                MD.replace("## [1.0.0] - 2024-01-01\n\n- c\n", ""),
            ),
            (
                "removed on one side, edited on the other",
                MD.replace("## [1.0.0] - 2024-01-01\n\n- c\n", ""),
                MD.replace("- c\n", "- c1\n"),
            ),
            (
                "both sides renamed the same section",
                MD.replace("## [1.1.0] - 2024-02-01", "## [1.1.1] - 2024-02-01"),
                MD.replace("## [1.1.0] - 2024-02-01", "## [1.2.0] - 2024-02-01"),
            ),
            (
                "the same release under two titles",
                MD.replace("## [1.1.0]", "## [1.2.0] - 2024-03-01\n\n- x\n\n## [1.1.0]"),
                MD.replace("## [1.1.0]", "## [1.2.0]\n\n- y\n\n## [1.1.0]"),
            ),
            (
                "the same versioned section added with different entries",
                MD.replace("## [1.1.0]", "## [1.2.0]\n\n- x\n\n## [1.1.0]"),
                MD.replace("## [1.1.0]", "## [1.2.0]\n\n- y\n\n## [1.1.0]"),
            ),
            (
                "sections reordered",
                MD.replace("- a\n", "- a2\n"),
                MD.replace(
                    "## [1.1.0] - 2024-02-01\n\n- b\n\n## [1.0.0] - 2024-01-01\n\n- c\n",
                    "## [1.0.0] - 2024-01-01\n\n- c\n\n## [1.1.0] - 2024-02-01\n\n- b\n",
                ),
            ),
            (
                "a title used twice",
                MD.replace("- a\n", "- a2\n"),
                MD.replace("## [1.0.0] - 2024-01-01", "## [1.1.0] - 2024-02-01"),
            ),
        ];
        for (what, ours, theirs) in cases {
            assert_eq!(sec(MD, &ours, &theirs), None, "{what}");
            assert_eq!(sec(MD, &theirs, &ours), None, "{what}");
            let m = merge(MD, &ours, &theirs);
            assert!(!matches!(m, Structured::Clean(_)), "{what}: {m:?}");
        }
    }

    #[test]
    fn parallel_additions_union_ours_first() {
        let ours = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n");
        let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * deps: c@2\n");
        let want = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n  * deps: c@2\n");
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn parallel_releases_at_top() {
        let ours = format!("2.0.0 / 2024-03-01\n==================\n\n  * Big\n\n{BASE}");
        let theirs = format!("1.0.1 / 2024-02-01\n==================\n\n  * Patch\n\n{BASE}");
        let want = format!(
            "2.0.0 / 2024-03-01\n==================\n\n  * Big\n\n\
             1.0.1 / 2024-02-01\n==================\n\n  * Patch\n\n{BASE}"
        );
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Clean(want));
    }

    /// yonk-lp0e (flask 864875099762): two releases added at the same place
    /// whose separating blank lines the line diff matched to the base's. The
    /// union must not glue theirs' heading to ours' last entry.
    #[test]
    fn parallel_sections_keep_their_separator() {
        let base = "Changes\n\n\n\nVersion 1.0\n-----------\n\n-   a\n";
        let ours =
            "Changes\n\nVersion 2.0\n-----------\n\n-   o\n\n\nVersion 1.0\n-----------\n\n-   a\n";
        let theirs =
            "Changes\n\nVersion 1.1\n-----------\n\n-   t\n\n\nVersion 1.0\n-----------\n\n-   a\n";
        let want = "Changes\n\nVersion 2.0\n-----------\n\n-   o\n\n\n\
                    Version 1.1\n-----------\n\n-   t\n\n\nVersion 1.0\n-----------\n\n-   a\n";
        assert_eq!(merge(base, ours, theirs), Structured::Clean(want.into()));
        // Markdown, one blank line between sections.
        let base = "# Changelog\n\n\n## 1.0\n\n- a\n";
        let ours = "# Changelog\n\n## 2.0\n\n- o\n\n## 1.0\n\n- a\n";
        let theirs = "# Changelog\n\n## 1.1\n\n- t\n\n## 1.0\n\n- a\n";
        let Structured::Clean(got) = merge(base, ours, theirs) else {
            panic!("expected a clean merge");
        };
        assert!(got.contains("- o\n\n## 1.1\n"), "{got}");
        // Parallel entries (no heading) are still unioned without a gap.
        let ours = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n");
        let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * deps: c@2\n");
        let want = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n  * deps: c@2\n");
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn same_entry_or_edits_are_not_unioned() {
        // The same entry added on both sides, among others: not written twice.
        let ours = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n  * x\n");
        let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n  * y\n");
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Unsupported);
        // The same line edited differently.
        let ours = BASE.replace("unreleased", "1.1.0 / 2024-02-01");
        let theirs = BASE.replace("unreleased", "2.0.0 / 2024-02-02");
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Unsupported);
        // Edited on one side, inserted at the same place on the other.
        let ours = BASE.replace("  * Fix a\n", "  * Fix a properly\n");
        let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n");
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Unsupported);
    }

    #[test]
    fn clean_line_merge_is_left_to_the_caller() {
        let ours = BASE.replace("  * Initial\n", "  * Initial release\n");
        let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n");
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Unsupported);
    }

    #[test]
    fn unsupported_inputs() {
        let ours = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n");
        let no_newline = BASE.trim_end();
        assert_eq!(merge(BASE, &ours, no_newline), Structured::Unsupported);
        let marker = format!("{BASE}{}\n", "<".repeat(MARKER));
        assert_eq!(merge(BASE, &ours, &marker), Structured::Unsupported);
    }

    /// Three versions where Myers and histogram line the edits up
    /// differently: Myers sees two pure insertions at one place (unioned),
    /// histogram merges the file cleanly (left to the caller's line merge,
    /// which writes `git merge`'s result, not the union).
    pub(crate) const UNION_ONLY_UNDER_MYERS: [&str; 3] = [
        "  * Fix x\n  * Add y\n  * Fix x\n",
        "  * Fix x\n  * Add y\n  * Bump z\n  * Fix x\n",
        "  * Add y\n  * Fix x\n  * Add y\n  * Add y\n  * Fix x\n",
    ];

    /// The other way round: Myers' conflict has a base section (left to
    /// the caller), histogram's is two pure insertions (unioned).
    pub(crate) const UNION_ONLY_UNDER_HISTOGRAM: [&str; 3] = [
        "  * Fix x\n===\n===\n",
        "  * Add y\n  * Fix x\nv2\n===\n===\n",
        "===\nv2\n  * Fix x\n===\n",
    ];

    #[test]
    fn honours_the_callers_diff_algorithm() {
        use line::DiffAlgorithm::{Histogram, Myers};
        let [b, o, t] = UNION_ONLY_UNDER_MYERS;
        let union = "  * Add y\n  * Fix x\n  * Add y\n  * Bump z\n  * Add y\n  * Fix x\n";
        assert_eq!(merge_with(b, o, t, Myers), Structured::Clean(union.into()));
        assert_eq!(merge(b, o, t), Structured::Clean(union.into()));
        assert_eq!(merge_with(b, o, t, Histogram), Structured::Unsupported);

        let [b, o, t] = UNION_ONLY_UNDER_HISTOGRAM;
        assert_eq!(merge_with(b, o, t, Myers), Structured::Unsupported);
        let union = "  * Add y\n===\nv2\n  * Fix x\nv2\n===\n";
        assert_eq!(
            merge_with(b, o, t, Histogram),
            Structured::Clean(union.into())
        );
    }

    #[test]
    fn conflicts_still_conflict_under_every_diff_algorithm() {
        for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            // The same entry added on both sides is not written twice.
            let ours = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n  * x\n");
            let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n  * y\n");
            assert_eq!(
                merge_with(BASE, &ours, &theirs, alg),
                Structured::Unsupported
            );
            // The same line edited differently.
            let ours = BASE.replace("unreleased", "1.1.0 / 2024-02-01");
            let theirs = BASE.replace("unreleased", "2.0.0 / 2024-02-02");
            assert_eq!(
                merge_with(BASE, &ours, &theirs, alg),
                Structured::Unsupported
            );
            // Parallel additions still union, ours first.
            let ours = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n");
            let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * deps: c@2\n");
            let want = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n  * deps: c@2\n");
            assert_eq!(
                merge_with(BASE, &ours, &theirs, alg),
                Structured::Clean(want),
                "{alg:?}"
            );
        }
    }

    /// A Keep a Changelog file with its closing link references.
    const KAC: &str = "\
# Changelog

## [Unreleased]

### Added

- a

## [1.0.0] - 2024-01-01

- c

[Unreleased]: https://g.example/o/r/compare/v1.0.0...HEAD
[1.0.0]: https://g.example/o/r/releases/tag/v1.0.0
";

    const UNRELEASED: &str = "[Unreleased]: https://g.example/o/r/compare/v1.0.0...HEAD\n";
    const V100: &str = "[1.0.0]: https://g.example/o/r/releases/tag/v1.0.0\n";

    /// `KAC` with release 1.1.0 cut: its entries under a new heading, the
    /// `[Unreleased]` link moved on and a `[1.1.0]` link added below it.
    fn cut_1_1_0() -> String {
        KAC.replace(
            "## [Unreleased]\n\n",
            "## [Unreleased]\n\n## [1.1.0] - 2024-02-01\n\n",
        )
        .replace(
            UNRELEASED,
            "[Unreleased]: https://g.example/o/r/compare/v1.1.0...HEAD\n\
             [1.1.0]: https://g.example/o/r/compare/v1.0.0...v1.1.0\n",
        )
    }

    fn line_merge_conflicts(base: &str, ours: &str, theirs: &str) -> bool {
        !diff3(base, ours, theirs, line::DiffAlgorithm::default()).is_clean()
    }

    #[test]
    fn link_refs_split_off_the_end() {
        let s = split_link_refs(KAC).unwrap();
        assert_eq!(s.main, KAC.replace(UNRELEASED, "").replace(V100, ""));
        let keys: Vec<&str> = s.refs.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["unreleased", "1.0.0"]);
        assert_eq!(s.tail, "");
        let with_tail = format!("{KAC}\n\n");
        assert_eq!(split_link_refs(&with_tail).unwrap().tail, "\n\n");
        // Labels match as Markdown matches them.
        assert_eq!(
            link_ref_key("[Foo  Bar]: https://x\n").as_deref(),
            Some("foo bar")
        );
        for (what, src) in [
            ("no block", BASE.to_owned()),
            (
                "glued to a paragraph",
                KAC.replace("- c\n\n[Unreleased]", "- c\n[Unreleased]"),
            ),
            ("inside a code fence", format!("```\n\n{UNRELEASED}")),
            ("a label twice", format!("{KAC}[unreleased]: https://y\n")),
            ("text after the block", format!("{KAC}\nThe end.\n")),
        ] {
            assert!(split_link_refs(&src).is_none(), "{what}");
        }
        for l in [
            "[a]:\n",
            "[]: x\n",
            " [a]: x\n",
            "[a]:x\n",
            "[a] x\n",
            "[a[b]]: x\n",
        ] {
            assert_eq!(link_ref_key(l), None, "{l}");
        }
    }

    #[test]
    fn link_refs_merge_by_label() {
        let ours = cut_1_1_0();
        // (what, theirs, wanted result given ours = release 1.1.0 cut)
        let cases: Vec<(&str, String, String)> = vec![
            (
                "a link added under [Unreleased] on the other side",
                KAC.replace("- c\n", "- c ([#7])\n").replace(
                    UNRELEASED,
                    &format!("{UNRELEASED}[#7]: https://g.example/o/r/pull/7\n"),
                ),
                ours.replace("- c\n", "- c ([#7])\n").replace(
                    "[1.0.0]:",
                    "[#7]: https://g.example/o/r/pull/7\n[1.0.0]:",
                ),
            ),
            (
                "the next link fixed on the other side",
                KAC.replace(V100, "[1.0.0]: https://g.example/o/r/tree/v1.0.0\n"),
                ours.replace(V100, "[1.0.0]: https://g.example/o/r/tree/v1.0.0\n"),
            ),
            (
                "the next link fixed, a link added after it",
                KAC.replace(
                    V100,
                    "[1.0.0]: https://g.example/o/r/tree/v1.0.0\n[#7]: https://g.example/o/r/pull/7\n",
                ),
                ours.replace(
                    V100,
                    "[1.0.0]: https://g.example/o/r/tree/v1.0.0\n[#7]: https://g.example/o/r/pull/7\n",
                ),
            ),
        ];
        for (what, theirs, want) in cases {
            assert!(line_merge_conflicts(KAC, &ours, &theirs), "{what}");
            assert_eq!(
                merge(KAC, &ours, &theirs),
                Structured::Clean(want.clone()),
                "{what}"
            );
            // Swapped, the same links (theirs' additions now come second).
            let m = merge(KAC, &theirs, &ours);
            assert!(matches!(m, Structured::Clean(_)), "{what} swapped: {m:?}");
        }
        // Labels both sides added at the same place: ours first; the same
        // label with the same link added on both sides: once.
        let add = |extra: &str| {
            KAC.replace(
                V100,
                &format!("[1.0.0]: https://g.example/o/r/tree/v1.0.0\n{extra}"),
            )
        };
        let ours = add("[#7]: https://g.example/o/r/pull/7\n[#9]: https://g.example/o/r/pull/9\n")
            .replace(
                UNRELEASED,
                "[Unreleased]: https://g.example/o/r/compare/v1.0.1...HEAD\n",
            );
        let theirs =
            add("[#8]: https://g.example/o/r/pull/8\n[#9]: https://g.example/o/r/pull/9\n");
        let want = add(
            "[#7]: https://g.example/o/r/pull/7\n[#8]: https://g.example/o/r/pull/8\n[#9]: https://g.example/o/r/pull/9\n",
        )
        .replace(UNRELEASED, "[Unreleased]: https://g.example/o/r/compare/v1.0.1...HEAD\n");
        assert!(line_merge_conflicts(KAC, &ours, &theirs));
        assert_eq!(merge(KAC, &ours, &theirs), Structured::Clean(want));
    }

    #[test]
    fn rst_link_targets_are_keyed_by_name() {
        for (l, want) in [
            (".. _1.0.0: https://x/1.0.0\n", Some("1.0.0")),
            (".. _Version 2: https://x\n", Some("version 2")),
            (".. _`Foo:  Bar`: https://x\n", Some("foo: bar")),
            (".. _a:b: https://x\n", Some("a:b")),
            (".. _1.0.0:\thttps://x\n", Some("1.0.0")),
            (".. _1.0.0:\n", None), // internal target / URI on the next line
            (".. _1.0.0:https://x\n", None), // no space after the colon
            (".. __: https://x\n", None), // anonymous
            ("   .. _a: https://x\n", None), // indented
            (".. _a\\: b: https://x\n", None), // escape
            (".. _`a: https://x\n", None), // unclosed quote
            (".. _: https://x\n", None),
            (".. note:: text\n", None),
        ] {
            assert_eq!(link_ref_key(l).as_deref(), want, "{l:?}");
        }
        let src =
            "Changes\n=======\n\n- a\n\n.. _1.1.0: https://x/1.1.0\n.. _1.0.0: https://x/1.0.0\n";
        let s = split_link_refs(src).unwrap();
        let keys: Vec<&str> = s.refs.iter().map(|r| r.key.as_str()).collect();
        assert_eq!(keys, ["1.1.0", "1.0.0"]);
        // A target whose URI continues on an indented line is not split off.
        let cont = "Changes\n=======\n\n- a\n\n.. _1.0.0: https://x/\n   1.0.0\n";
        assert!(split_link_refs(cont).is_none());
    }

    #[test]
    fn rst_link_targets_merge_by_name() {
        const RST: &str = "Changes\n=======\n\nVersion 1.1.0\n-------------\n\nUnreleased\n\n- a\n\nVersion 1.0.0\n-------------\n\n- b\n\n.. _1.0.0: https://x/compare/0.9.0...1.0.0\n.. _0.9.0: https://x/tag/0.9.0\n";
        let cut = RST
            .replace("Unreleased\n", "Released 2024-03-01\n")
            .replace(
                ".. _1.0.0:",
                ".. _1.1.0: https://x/compare/1.0.0...1.1.0\n.. _1.0.0:",
            );
        let fix = RST.replace("compare/0.9.0...1.0.0", "tree/1.0.0");
        assert!(line_merge_conflicts(RST, &cut, &fix));
        let want = cut.replace("compare/0.9.0...1.0.0", "tree/1.0.0");
        assert_eq!(merge(RST, &cut, &fix), Structured::Clean(want));
        assert!(matches!(merge(RST, &fix, &cut), Structured::Clean(_)));
        // The same target changed differently on both sides: never clean.
        let other = RST.replace("compare/0.9.0...1.0.0", "tag/1.0.0").replace(
            ".. _1.0.0:",
            ".. _1.1.0: https://x/compare/1.0.0...1.1.1\n.. _1.0.0:",
        );
        for (o, t) in [(&cut, &other), (&other, &cut), (&fix, &other)] {
            assert_eq!(
                merge_link_refs(RST, o, t, &marks(), line::DiffAlgorithm::default()),
                None
            );
            for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                assert!(!matches!(merge_with(RST, o, t, alg), Structured::Clean(_)));
            }
        }
        // Names match case-insensitively: a label twice is no block.
        assert!(split_link_refs(&format!("{RST}.. _1.0.0: https://y\n")).is_none());
        assert!(split_link_refs(&format!("{RST}.. _V: https://y\n.. _v: https://z\n")).is_none());
    }

    #[test]
    fn link_ref_conflicts_stay_conflicts() {
        let unreleased = |v: &str| {
            KAC.replace(
                UNRELEASED,
                &format!("[Unreleased]: https://g.example/o/r/compare/v{v}...HEAD\n"),
            )
        };
        let cases: Vec<(&str, String, String)> = vec![
            (
                "two releases cut in parallel both move [Unreleased]",
                cut_1_1_0(),
                unreleased("2.0.0").replace(
                    "[1.0.0]:",
                    "[2.0.0]: https://g.example/o/r/compare/v1.0.0...v2.0.0\n[1.0.0]:",
                ),
            ),
            (
                "the same label, differently cased, changed on both sides",
                unreleased("1.1.0"),
                KAC.replace(
                    UNRELEASED,
                    "[unreleased]: https://g.example/o/r/compare/v2.0.0...HEAD\n",
                ),
            ),
            (
                "the same new label with two links",
                cut_1_1_0(),
                KAC.replace(
                    UNRELEASED,
                    &format!("{UNRELEASED}[1.1.0]: https://g.example/o/r/tree/v1.1.0\n"),
                ),
            ),
            (
                "a label changed on one side, removed on the other",
                cut_1_1_0().replace(V100, "[1.0.0]: https://g.example/o/r/tree/v1.0.0\n"),
                KAC.replace(V100, ""),
            ),
            (
                "labels reordered on one side",
                cut_1_1_0(),
                KAC.replace(
                    &format!("{UNRELEASED}{V100}"),
                    &format!("{V100}{UNRELEASED}"),
                )
                .replace("- c\n", "- c!\n"),
            ),
            (
                "a block label also defined above the block",
                cut_1_1_0(),
                KAC.replace("- c\n", &format!("- c\n\n{V100}")).replace(
                    UNRELEASED,
                    &format!("{UNRELEASED}[#7]: https://g.example/o/r/pull/7\n"),
                ),
            ),
            (
                "links merge, but the same entry is edited on both sides",
                cut_1_1_0().replace("- c\n", "- c1\n"),
                KAC.replace("- c\n", "- c2\n")
                    .replace(V100, "[1.0.0]: https://g.example/o/r/tree/v1.0.0\n"),
            ),
            (
                "the trailing blank lines changed on both sides",
                format!("{}\n", cut_1_1_0()),
                format!(
                    "{}\n\n",
                    KAC.replace(V100, "[1.0.0]: https://g.example/o/r/tree/v1.0.0\n")
                ),
            ),
        ];
        for (what, ours, theirs) in cases {
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                assert_eq!(
                    merge_link_refs(KAC, o, t, &marks(), line::DiffAlgorithm::default()),
                    None,
                    "{what}"
                );
                for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                    let m = merge_with(KAC, o, t, alg);
                    assert!(!matches!(m, Structured::Clean(_)), "{what} {alg:?}: {m:?}");
                }
            }
        }
    }

    /// The cases under `fixtures/changelog_human/<repo>_<commit>`: real
    /// changelog merges from the public benchmark repos where git's line
    /// merge conflicts, cut to the lines above the long common tail. Each has
    /// the person's merged file as `expected`, and `side_order` (`theirs`)
    /// when they put the other branch's entries first.
    fn human_cases() -> Vec<(std::path::PathBuf, SideOrder)> {
        let dir =
            crate::test_support::manifest_dir().join("src/structured/fixtures/changelog_human");
        let mut out: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().path())
            .map(|d| {
                let order = match std::fs::read_to_string(d.join("side_order")) {
                    Ok(s) if s.trim() == "theirs" => SideOrder::TheirsFirst,
                    Ok(s) => panic!("{d:?}: side_order {s:?}"),
                    Err(_) => SideOrder::OursFirst,
                };
                (d, order)
            })
            .collect();
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    fn read3(d: &std::path::Path) -> (String, String, String, String, String) {
        let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
        (
            read("path").trim().to_owned(),
            read("base"),
            read("ours"),
            read("theirs"),
            read("expected"),
        )
    }

    /// yonk-slg.66: real changelog merges from three benchmark repos (click,
    /// express, typeorm) come out as the person wrote them, through the
    /// whole merge driver, under both line diffs. Under the other side order
    /// each one differs, so the order is what these cases pin; except where
    /// both sides cut a release at the same place, which the versions order
    /// (higher first, yonk-c0tl) under either side order.
    #[test]
    fn real_merges_match_the_human_file() {
        use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
        let cases = human_cases();
        let repos: HashSet<&str> = cases
            .iter()
            .map(|(d, _)| {
                let name = d.file_name().unwrap().to_str().unwrap();
                name.split('_').next().unwrap()
            })
            .collect();
        assert!(repos.len() >= 3, "{repos:?}");
        assert!(cases.iter().any(|(_, o)| *o == SideOrder::TheirsFirst));
        assert!(cases.iter().any(|(_, o)| *o == SideOrder::OursFirst));
        for (d, order) in &cases {
            let (path, base, ours, theirs, human) = read3(d);
            let path = std::path::Path::new(&path);
            assert!(is_changelog_name(path.to_str().unwrap()), "{d:?}");
            assert!(line_merge_conflicts(&base, &ours, &theirs), "{d:?}");
            for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                let opts = MergeOptions {
                    line: line::MergeOptions {
                        diff_algorithm: alg,
                        ..line::MergeOptions::default()
                    },
                    ..MergeOptions::default()
                };
                let run = |o: SideOrder| {
                    with_side_order(o, || {
                        merge_files_report(path, &base, &ours, &theirs, &opts).unwrap()
                    })
                };
                let r = run(*order);
                assert_eq!(
                    r.outcome,
                    MergeOutcome::Clean(human.clone()),
                    "{d:?} {alg:?}"
                );
                let other = match order {
                    SideOrder::OursFirst => SideOrder::TheirsFirst,
                    SideOrder::TheirsFirst => SideOrder::OursFirst,
                };
                let r = run(other);
                let by_version =
                    d.ends_with("jinja_13cc9f410c3c") || d.ends_with("werkzeug_6f461e948551");
                assert!(
                    matches!(&r.outcome, MergeOutcome::Clean(t) if (*t == human) == by_version),
                    "{d:?}"
                );
            }
        }
    }

    /// yonk-4ywu: where both sides inserted at the same place and their
    /// insertions end with different numbers of blank lines, the union keeps
    /// the smaller count if the file's own separator follows the conflict,
    /// and each side's own blank lines if nothing does. Both side orders
    /// give the same text up to the order of the entries.
    #[test]
    fn union_keeps_the_smaller_blank_tail_before_the_next_section() {
        let base = "\
Version 8.2.2
-------------

Unreleased

-   a

Version 8.2.1
-------------

-   old
";
        let entries = |lines: &str| base.replace("-   a\n", &format!("-   a\n{lines}"));
        let release = |v: &str, tail: &str| {
            base.replace(
                "Version 8.2.2\n",
                &format!("Version {v}\n-------------\n\n-   {v}\n{tail}Version 8.2.2\n"),
            )
        };
        // (ours, theirs, the merge: ours first)
        let cases: Vec<(String, String, String)> = vec![
            // click b2f26437c762: theirs also moved to two blank lines
            // before 8.2.1; the merge keeps one.
            (
                entries("-   o\n"),
                entries("-   t\n\n"),
                entries("-   o\n-   t\n"),
            ),
            (
                entries("-   o\n\n"),
                entries("-   t\n"),
                entries("-   o\n-   t\n"),
            ),
            (
                entries("-   o\n\n\n"),
                entries("-   t\n\n"),
                entries("-   o\n\n-   t\n\n"),
            ),
            // The same tail on both sides is left alone.
            (
                entries("-   o\n\n"),
                entries("-   t\n\n"),
                entries("-   o\n\n-   t\n\n"),
            ),
            // Two releases cut in parallel with no blank line after the
            // conflict, in a file with one blank line between releases:
            // both keep one (werkzeug 6f461e948551, yonk-lxlb; the file's
            // separator decides, see the next test).
            (
                release("9.0", "\n\n"),
                release("8.3", "\n"),
                base.replace(
                    "Version 8.2.2\n",
                    "Version 9.0\n-------------\n\n-   9.0\n\n\
                     Version 8.3\n-------------\n\n-   8.3\n\nVersion 8.2.2\n",
                ),
            ),
        ];
        for (ours, theirs, want) in &cases {
            for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                assert!(line_merge_conflicts(base, ours, theirs), "{ours}\n{theirs}");
                let got = merge_with(base, ours, theirs, alg);
                assert_eq!(
                    got,
                    Structured::Clean(want.clone()),
                    "{alg:?}\n{ours}\n{theirs}"
                );
                let swapped = with_side_order(SideOrder::TheirsFirst, || {
                    merge_with(base, ours, theirs, alg)
                });
                let Structured::Clean(swapped) = swapped else {
                    panic!("{swapped:?}");
                };
                assert_eq!(sorted_lines(&swapped), sorted_lines(want), "{alg:?}");
            }
        }
    }

    /// yonk-lxlb: two releases cut in parallel, no blank line after the
    /// conflict, the insertions ending with different numbers of blank
    /// lines. Each keeps at most as many as the file has between the first
    /// two releases below the conflict, never gaining one: jinja
    /// `13cc9f410c3c` (two between releases: two and one kept) and werkzeug
    /// `6f461e948551` (one: one in both places). Where that separator is not
    /// known, each side keeps its own. Both side orders keep the same lines.
    #[test]
    fn union_trims_blank_tails_to_the_files_own_release_separator() {
        let release = |v: &str, blanks: usize| {
            format!(
                "Version {v}\n-------------\n\n-   {v}\n{}",
                "\n".repeat(blanks)
            )
        };
        // A base whose first two releases have `gap` blank lines between them.
        let base = |gap: usize| format!("{}{}", release("2.0", gap), release("1.0", 0));
        // ours and theirs each put a release on top of `base`.
        let side = |base: &str, v: &str, blanks: usize| format!("{}{base}", release(v, blanks));
        // (base, ours' tail, theirs' tail, the merge's tails: ours, theirs)
        let cases: Vec<(String, usize, usize, usize, usize)> = vec![
            // jinja 13cc9f410c3c: two between releases.
            (base(2), 2, 1, 2, 1),
            (base(2), 1, 2, 1, 2),
            // werkzeug 6f461e948551: one between releases.
            (base(1), 2, 1, 1, 1),
            (base(1), 1, 2, 1, 1),
            (base(1), 3, 2, 1, 1),
            (base(2), 3, 1, 2, 1),
            // The same tail on both sides is left alone.
            (base(1), 2, 2, 2, 2),
            // One release below the conflict: the separator is not known,
            // each side keeps its own.
            (release("2.0", 0), 2, 1, 2, 1),
            // Headings with no blank line between them: not known either.
            (base(0), 2, 1, 2, 1),
        ];
        for (base, to, tt, wo, wt) in &cases {
            let ours = side(base, "9.0", *to);
            let theirs = side(base, "8.3", *tt);
            let want = format!("{}{}{base}", release("9.0", *wo), release("8.3", *wt));
            for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                assert!(
                    line_merge_conflicts(base, &ours, &theirs),
                    "{ours}\n{theirs}"
                );
                let got = merge_with(base, &ours, &theirs, alg);
                assert_eq!(
                    got,
                    Structured::Clean(want.clone()),
                    "{alg:?}\n{ours}\n{theirs}"
                );
                let swapped = with_side_order(SideOrder::TheirsFirst, || {
                    merge_with(base, &ours, &theirs, alg)
                });
                // Two releases: the higher version first under either side
                // order (yonk-c0tl), with the same blank lines.
                assert_eq!(swapped, Structured::Clean(want.clone()), "{alg:?}");
            }
        }
    }

    /// Lines without their order, to compare two merges' entries.
    fn sorted_lines(s: &str) -> Vec<&str> {
        let mut v: Vec<&str> = s.lines().collect();
        v.sort_unstable();
        v
    }

    /// Theirs first changes only the order: every changelog fixture, and the
    /// unit cases here, conflict under both orders or merge clean under
    /// both, with the same lines.
    #[test]
    fn side_order_changes_only_the_order() {
        let fixtures = crate::test_support::manifest_dir().join("src/structured/fixtures");
        let mut cases: Vec<(String, String, String)> = Vec::new();
        for d in std::fs::read_dir(&fixtures).unwrap() {
            let d = d.unwrap().path();
            let Ok(path) = std::fs::read_to_string(d.join("path")) else {
                continue;
            };
            if is_changelog_name(path.trim()) {
                let read = |f: &str| std::fs::read_to_string(d.join(f)).unwrap();
                cases.push((read("base"), read("ours"), read("theirs")));
            }
        }
        for (d, _) in human_cases() {
            let (_, b, o, t, _) = read3(&d);
            cases.push((b, o, t));
        }
        let add = |s: &str, line: &str| s.replace("  * Fix a\n", &format!("  * Fix a\n{line}"));
        cases.push((
            BASE.into(),
            add(BASE, "  * Add b\n"),
            add(BASE, "  * deps: c@2\n"),
        ));
        cases.push((
            BASE.into(),
            add(BASE, "  * Add b\n  * x\n"),
            add(BASE, "  * Add b\n  * y\n"),
        ));
        let release =
            |v: &str| format!("{v} / 2024-03-01\n==================\n\n  * {v}\n\n{BASE}");
        cases.push((BASE.into(), release("2.0.0"), release("1.0.1")));
        cases.push((
            BASE.into(),
            release("2.0.0"),
            release("2.0.0").replace("  * 2", "  * x"),
        ));
        cases.push((
            MD.into(),
            MD.replace("- b\n", "- b1\n"),
            MD.replace("- b\n", "- b2\n"),
        ));
        assert!(cases.len() > 15, "{}", cases.len());
        let (mut clean, mut conflict) = (0, 0);
        for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            for (b, o, t) in &cases {
                let ours_first = merge_with(b, o, t, alg);
                let theirs_first =
                    with_side_order(SideOrder::TheirsFirst, || merge_with(b, o, t, alg));
                match (&ours_first, &theirs_first) {
                    (Structured::Clean(x), Structured::Clean(y)) => {
                        assert_eq!(sorted_lines(x), sorted_lines(y), "{o}\n{t}");
                        clean += 1;
                    }
                    (x, y) => {
                        assert!(!matches!(x, Structured::Clean(_)), "{x:?} {y:?}");
                        assert!(!matches!(y, Structured::Clean(_)), "{x:?} {y:?}");
                        conflict += 1;
                    }
                }
            }
        }
        assert!(clean > 0 && conflict > 0, "{clean} {conflict}");
    }

    #[test]
    fn theirs_first_puts_theirs_entries_first() {
        let ours = BASE.replace("  * Fix a\n", "  * Fix a\n  * Add b\n");
        let theirs = BASE.replace("  * Fix a\n", "  * Fix a\n  * deps: c@2\n");
        let want = BASE.replace("  * Fix a\n", "  * Fix a\n  * deps: c@2\n  * Add b\n");
        let got = with_side_order(SideOrder::TheirsFirst, || merge(BASE, &ours, &theirs));
        assert_eq!(got, Structured::Clean(want));
        // Two releases cut at the top whose headings are not versions:
        // theirs' heading first.
        let ours = format!("next / 2024-03-01\n=================\n\n  * Big\n\n{BASE}");
        let theirs = format!("patch / 2024-02-01\n==================\n\n  * Patch\n\n{BASE}");
        let want = format!(
            "patch / 2024-02-01\n==================\n\n  * Patch\n\n\
             next / 2024-03-01\n=================\n\n  * Big\n\n{BASE}"
        );
        let got = with_side_order(SideOrder::TheirsFirst, || merge(BASE, &ours, &theirs));
        assert_eq!(got, Structured::Clean(want));
    }

    #[test]
    fn releases_parse_and_order() {
        let r = Release::parse;
        for (title, core, pre) in [
            ("8.2.2", vec![8, 2, 2], None),
            ("Version 3.1.0", vec![3, 1, 0], None),
            ("[1.2.0] - 2024-03-01", vec![1, 2, 0], None),
            ("v2.0 (2024-01-01)", vec![2, 0], None),
            ("1.0.0 / 2024-01-01", vec![1, 0, 0], None),
            ("[1.3.0-rc.1] - 2024-02-01", vec![1, 3, 0], Some("rc.1")),
        ] {
            assert_eq!(r(title), Some(Release { core, pre }), "{title}");
        }
        for title in [
            "Unreleased",
            "2024-03-01",
            "Version 3",
            "1.2.0rc1",
            "3.x",
            "1.-2",
            "1.99999999999999999999.0",
        ] {
            assert_eq!(r(title), None, "{title}");
        }
        use Ordering::*;
        for (a, b, want) in [
            ("2.0.0", "1.9.9", Greater),
            ("1.10.0", "1.9.0", Greater),
            ("2.11", "2.10.2", Greater),
            ("1.2", "1.2.0", Equal),
            ("1.0.0", "1.0.0-rc.1", Greater),
            ("1.0.0-rc.2", "1.0.0-rc.10", Less),
            ("1.0.0-alpha", "1.0.0-alpha.1", Less),
            ("1.0.0-beta", "1.0.0-alpha.9", Greater),
            ("1.0.0-1", "1.0.0-alpha", Less),
        ] {
            let (x, y) = (r(a).unwrap(), r(b).unwrap());
            assert_eq!(x.cmp(&y), want, "{a} {b}");
            assert_eq!(y.cmp(&x), want.reverse(), "{b} {a}");
        }
    }

    /// yonk-c0tl: both sides add a new release heading at the same place:
    /// the higher version goes first under either side order, in Markdown,
    /// reStructuredText and Keep a Changelog styles, and every entry is kept.
    #[test]
    fn parallel_releases_go_higher_version_first() {
        let cases: Vec<(&str, String, String, String)> = vec![
            (
                "## 8.2.2",
                "# Changes\n\n## 8.2.1\n\n- a\n".into(),
                "# Changes\n\n## 8.2.2\n\n- fix\n\n## 8.2.1\n\n- a\n".into(),
                "# Changes\n\n## 8.3.0\n\n- feature\n\n## 8.2.1\n\n- a\n".into(),
            ),
            (
                "Version 3.1.0",
                "Changes\n=======\n\nVersion 3.0.0\n-------------\n\n-   a\n".into(),
                "Changes\n=======\n\nVersion 3.0.1\n-------------\n\n-   fix\n\n\
                 Version 3.0.0\n-------------\n\n-   a\n"
                    .into(),
                "Changes\n=======\n\nVersion 3.1.0\n-------------\n\n-   feature\n\n\
                 Version 3.0.0\n-------------\n\n-   a\n"
                    .into(),
            ),
            (
                "[1.2.0] - date",
                MD.into(),
                MD.replace(
                    "## [1.1.0]",
                    "## [1.1.1] - 2024-02-10\n\n- fix\n\n## [1.1.0]",
                ),
                MD.replace(
                    "## [1.1.0]",
                    "## [1.2.0] - 2024-03-01\n\n### Added\n\n- feature\n\n## [1.1.0]",
                ),
            ),
            (
                "setext, with a date",
                BASE.into(),
                format!("1.0.1 / 2024-02-01\n==================\n\n  * Patch\n\n{BASE}"),
                format!("2.0.0 / 2024-03-01\n==================\n\n  * Big\n\n{BASE}"),
            ),
        ];
        for (what, base, ours, theirs) in &cases {
            for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                for (o, t) in [(ours, theirs), (theirs, ours)] {
                    for order in [SideOrder::OursFirst, SideOrder::TheirsFirst] {
                        let got = with_side_order(order, || merge_with(base, o, t, alg));
                        let Structured::Clean(got) = got else {
                            panic!("{what} {alg:?} {order:?}: {got:?}");
                        };
                        // Theirs' (the higher) release heading comes first.
                        let first = |s: &str| {
                            s.lines()
                                .find(|l| !base.contains(*l) && !l.starts_with(['-', ' ', '=']))
                                .map(str::to_owned)
                        };
                        assert_eq!(
                            first(&got),
                            first(theirs),
                            "{what} {alg:?} {order:?}\n{got}"
                        );
                        // Nothing dropped, nothing doubled.
                        let mut want: Vec<&str> = ours.lines().chain(theirs.lines()).collect();
                        let mut base_lines: Vec<&str> = base.lines().collect();
                        want.sort_unstable();
                        base_lines.sort_unstable();
                        let mut have = sorted_lines(&got);
                        have.extend(base_lines.iter().copied());
                        have.sort_unstable();
                        fn blank(v: Vec<&str>) -> Vec<&str> {
                            v.into_iter().filter(|l| !l.trim().is_empty()).collect()
                        }
                        assert_eq!(blank(have), blank(want), "{what} {alg:?} {order:?}\n{got}");
                    }
                }
            }
        }
        // Exact text, section merge and union alike.
        let base = &cases[0].1;
        let want = "# Changes\n\n## 8.3.0\n\n- feature\n\n## 8.2.2\n\n- fix\n\n## 8.2.1\n\n- a\n";
        assert_eq!(
            merge(base, &cases[0].2, &cases[0].3),
            Structured::Clean(want.into())
        );
        let ours = MD.replace(
            "## [Unreleased]\n\n### Added\n\n- a\n\n",
            "## [Unreleased]\n\n### Added\n\n- a\n\n## [1.2.0]\n\n### Fixed\n\n- y\n\n",
        );
        let theirs = MD.replace(
            "## [Unreleased]\n\n### Added\n\n- a\n\n",
            "## [Unreleased]\n\n### Added\n\n- a\n\n## [2.0.0]\n\n### Added\n\n- x\n\n",
        );
        let want = MD.replace(
            "## [Unreleased]\n\n### Added\n\n- a\n\n",
            "## [Unreleased]\n\n### Added\n\n- a\n\n## [2.0.0]\n\n### Added\n\n- x\n\n\
             ## [1.2.0]\n\n### Fixed\n\n- y\n\n",
        );
        assert_eq!(sec(MD, &ours, &theirs), Some(want.clone()));
        assert_eq!(sec(MD, &theirs, &ours), Some(want));
    }

    /// yonk-c0tl: where either heading is not a version, or the versions
    /// don't order whole blocks, the side order decides as before.
    #[test]
    fn unordered_releases_keep_the_side_order() {
        let base = "# Changes\n\n## 1.0.0\n\n- a\n";
        let add = |h: &str| base.replace("## 1.0.0", &format!("{h}\n\n- {h}\n\n## 1.0.0"));
        for (ours, theirs) in [
            // Not versions.
            ("## Unreleased", "## 2.0.0"),
            ("## 1.1.0", "## 2024-03-01"),
            ("## 1.1.0", "## 2.x"),
            // Equal versions under different spellings.
            ("## 1.2", "## 1.2.0"),
            // Interleaved blocks of releases.
            ("## 3.0.0\n\n- c\n\n## 1.1.0", "## 2.0.0"),
            // Entries under a new release on one side only.
            ("- entry", "## 2.0.0"),
        ] {
            let (o, t) = (add(ours), add(theirs));
            for order in [SideOrder::OursFirst, SideOrder::TheirsFirst] {
                let got = with_side_order(order, || merge(base, &o, &t));
                let Structured::Clean(got) = got else {
                    panic!("{ours} {theirs} {order:?}: {got:?}");
                };
                let (first, second) = match order {
                    SideOrder::OursFirst => (ours, theirs),
                    SideOrder::TheirsFirst => (theirs, ours),
                };
                let at = |h: &str| -> usize { got.find(&format!("- {h}\n")).unwrap() };
                assert!(at(first) < at(second), "{ours} {theirs} {order:?}\n{got}");
            }
        }
        // The same release on both sides still conflicts.
        let m = merge(base, &add("## 2.0.0"), &add("## 2.0.0 - 2024-03-01"));
        assert!(!matches!(m, Structured::Clean(_)), "{m:?}");
    }

    /// Link reference definitions, one per label, as `split_link_refs`
    /// cuts them.
    fn link_refs(labels: &[&str]) -> Vec<LinkRef<'static>> {
        labels
            .iter()
            .map(|l| {
                let line: &'static str = Box::leak(format!("[{l}]: https://x/{l}\n").into());
                LinkRef {
                    key: link_ref_key(line).unwrap(),
                    line,
                }
            })
            .collect()
    }

    /// (what, base, ours, theirs, wanted labels).
    type LinkCase<'a> = (
        &'a str,
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
        &'a [&'a str],
    );

    /// The labels of `merge_refs`.
    fn merged_labels(b: &[&str], o: &[&str], t: &[&str]) -> Option<Vec<String>> {
        let lines = merge_refs(&link_refs(b), &link_refs(o), &link_refs(t))?;
        Some(lines.iter().map(|l| link_ref_key(l).unwrap()).collect())
    }

    /// yonk-6gcb: labels both sides added at the same place go higher
    /// version first, as the headings do, whichever side added which.
    #[test]
    fn parallel_release_links_go_higher_version_first() {
        let cases: &[LinkCase] = &[
            (
                "before the next release",
                &["Unreleased", "1.0.0"],
                &["Unreleased", "1.1.1", "1.0.0"],
                &["Unreleased", "2.0.0", "1.0.0"],
                &["unreleased", "2.0.0", "1.1.1", "1.0.0"],
            ),
            (
                "runs of several, v-prefixed",
                &["Unreleased", "v1.0.0"],
                &["Unreleased", "v1.1.1", "v1.1.0", "v1.0.0"],
                &["Unreleased", "v2.0.0", "v2.0.0-rc.1", "v1.0.0"],
                &[
                    "unreleased",
                    "v2.0.0",
                    "v2.0.0-rc.1",
                    "v1.1.1",
                    "v1.1.0",
                    "v1.0.0",
                ],
            ),
            (
                "at the end of the block",
                &["Unreleased"],
                &["Unreleased", "1.1.1"],
                &["Unreleased", "2.0.0"],
                &["unreleased", "2.0.0", "1.1.1"],
            ),
            (
                "pre-releases",
                &["1.0.0"],
                &["2.0.0-alpha", "1.0.0"],
                &["2.0.0-beta.2", "1.0.0"],
                &["2.0.0-beta.2", "2.0.0-alpha", "1.0.0"],
            ),
        ];
        for (what, b, o, t, want) in cases {
            for (o, t) in [(o, t), (t, o)] {
                assert_eq!(
                    merged_labels(b, o, t).as_deref(),
                    Some(want.iter().map(|w| w.to_string()).collect::<Vec<_>>()).as_deref(),
                    "{what}"
                );
            }
        }

        // The whole file, under both side orders: the headings and the links
        // agree on newest first, and every line is kept once.
        let base = KAC.replace(UNRELEASED, "");
        let cut = |v: &str, entry: &str| {
            base.replace(
                "## [1.0.0]",
                &format!("## [{v}] - 2024-03-01\n\n- {entry}\n\n## [1.0.0]"),
            )
            .replace(
                V100,
                &format!("[{v}]: https://g.example/o/r/compare/v1.0.0...v{v}\n{V100}"),
            )
        };
        let (ours, theirs) = (cut("1.1.1", "fix"), cut("2.0.0", "big"));
        let want = base
            .replace(
                "## [1.0.0]",
                "## [2.0.0] - 2024-03-01\n\n- big\n\n## [1.1.1] - 2024-03-01\n\n- fix\n\n## [1.0.0]",
            )
            .replace(
                V100,
                &format!(
                    "[2.0.0]: https://g.example/o/r/compare/v1.0.0...v2.0.0\n\
                     [1.1.1]: https://g.example/o/r/compare/v1.0.0...v1.1.1\n{V100}"
                ),
            );
        assert!(line_merge_conflicts(&base, &ours, &theirs));
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            for order in [SideOrder::OursFirst, SideOrder::TheirsFirst] {
                for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
                    let got = with_side_order(order, || merge_with(&base, o, t, alg));
                    assert_eq!(got, Structured::Clean(want.clone()), "{order:?} {alg:?}");
                }
            }
        }
    }

    /// yonk-6gcb: where a label is not a version, the versions don't order
    /// whole runs, or the block is not newest first, the side order decides
    /// as before (ours first here).
    #[test]
    fn unordered_release_links_keep_the_side_order() {
        let cases: &[LinkCase] = &[
            (
                "not a version",
                &["1.0.0"],
                &["#7", "1.0.0"],
                &["2.0.0", "1.0.0"],
                &["#7", "2.0.0", "1.0.0"],
            ),
            (
                "not a version on one side of a run",
                &["1.0.0"],
                &["1.1.0", "#7", "1.0.0"],
                &["2.0.0", "1.0.0"],
                &["1.1.0", "#7", "2.0.0", "1.0.0"],
            ),
            (
                "equal versions",
                &["1.0.0"],
                &["1.2", "1.0.0"],
                &["1.2.0", "1.0.0"],
                &["1.2", "1.2.0", "1.0.0"],
            ),
            (
                "interleaved",
                &["1.0.0"],
                &["3.0.0", "1.1.0", "1.0.0"],
                &["2.0.0", "1.0.0"],
                &["3.0.0", "1.1.0", "2.0.0", "1.0.0"],
            ),
            (
                "already higher first",
                &["1.0.0"],
                &["2.0.0", "1.0.0"],
                &["1.1.1", "1.0.0"],
                &["2.0.0", "1.1.1", "1.0.0"],
            ),
            (
                "oldest first: a lower release above",
                &["0.9.0", "1.0.0"],
                &["0.9.0", "1.0.0", "1.1.1"],
                &["0.9.0", "1.0.0", "2.0.0"],
                &["0.9.0", "1.0.0", "1.1.1", "2.0.0"],
            ),
            (
                "oldest first: a higher release below",
                &["0.9.0", "3.0.0"],
                &["0.9.0", "1.1.1", "3.0.0"],
                &["0.9.0", "2.0.0", "3.0.0"],
                &["0.9.0", "1.1.1", "2.0.0", "3.0.0"],
            ),
        ];
        for (what, b, o, t, want) in cases {
            assert_eq!(
                merged_labels(b, o, t).as_deref(),
                Some(want.iter().map(|w| w.to_string()).collect::<Vec<_>>()).as_deref(),
                "{what}"
            );
        }
        // The whole file, links listed oldest first: the side order decides.
        let base = KAC.replace(UNRELEASED, "");
        let add = |v: &str| format!("{base}[{v}]: https://x/{v}\n");
        let (ours, theirs) = (add("1.1.1"), add("2.0.0"));
        assert!(line_merge_conflicts(&base, &ours, &theirs));
        for (order, want) in [
            (SideOrder::OursFirst, ["1.1.1", "2.0.0"]),
            (SideOrder::TheirsFirst, ["2.0.0", "1.1.1"]),
        ] {
            let got = with_side_order(order, || merge(&base, &ours, &theirs));
            let want = format!(
                "{base}[{}]: https://x/{}\n[{}]: https://x/{}\n",
                want[0], want[0], want[1], want[1]
            );
            assert_eq!(got, Structured::Clean(want), "{order:?}");
        }
        // The same label added differently on both sides still conflicts.
        let o = link_refs(&["2.0.0", "1.0.0"]);
        let mut t = link_refs(&["2.0.0", "1.0.0"]);
        t[0].line = "[2.0.0]: https://y/2.0.0\n";
        assert_eq!(merge_refs(&link_refs(&["1.0.0"]), &o, &t), None);
    }

    #[test]
    fn side_order_scope_is_restored() {
        assert_eq!(side_order(), SideOrder::OursFirst);
        with_side_order(SideOrder::TheirsFirst, || {
            assert_eq!(side_order(), SideOrder::TheirsFirst);
            with_side_order(SideOrder::OursFirst, || {
                assert_eq!(side_order(), SideOrder::OursFirst);
            });
            assert_eq!(side_order(), SideOrder::TheirsFirst);
        });
        assert_eq!(side_order(), SideOrder::OursFirst);
        let unwound = std::panic::catch_unwind(|| {
            with_side_order(SideOrder::TheirsFirst, || panic!("unwind"));
        });
        assert!(unwound.is_err());
        assert_eq!(side_order(), SideOrder::OursFirst);
    }

    /// Every side order, diff algorithm and side swap gives `want` for the
    /// swap-independent cases (`want_swapped` when ours and theirs differ).
    fn all_merges(base: &str, ours: &str, theirs: &str, want: &str, swapped: &str) {
        for alg in [line::DiffAlgorithm::Myers, line::DiffAlgorithm::Histogram] {
            for order in [SideOrder::OursFirst, SideOrder::TheirsFirst] {
                for (o, t, w) in [(ours, theirs, want), (theirs, ours, swapped)] {
                    let got = with_side_order(order, || merge_with(base, o, t, alg));
                    assert_eq!(got, Structured::Clean(w.into()), "{alg:?} {order:?}");
                }
            }
        }
    }

    #[test]
    fn end_of_file_releases_go_higher_first() {
        let base = "# Changelog\n\n## Unreleased\n\n- a\n";
        let ours = format!("{base}\n## 1.0.1\n\n- x\n");
        let theirs = format!("{base}\n## 1.1.0\n\n- y\n");
        let want = format!("{base}\n## 1.1.0\n\n- y\n\n## 1.0.1\n\n- x\n");
        assert_eq!(sec(base, &ours, &theirs), Some(want.clone()));
        all_merges(base, &ours, &theirs, &want, &want);
    }

    #[test]
    fn end_of_file_oldest_first_keeps_the_side_order() {
        let base = "# Changelog\n\n## 1.0.0\n\n- a\n";
        let ours = format!("{base}\n## 1.1.0\n\n- x\n");
        let theirs = format!("{base}\n## 1.2.0\n\n- y\n");
        let want = format!("{base}\n## 1.1.0\n\n- x\n\n## 1.2.0\n\n- y\n");
        assert_eq!(sec(base, &ours, &theirs), Some(want));
    }

    #[test]
    fn subsection_under_the_previous_release_stays_there() {
        let ours = MD.replace(
            "## [1.1.0]",
            "### Fixed\n\n- f\n\n## [1.2.0]\n\n- y\n\n## [1.1.0]",
        );
        let theirs = MD.replace("## [1.1.0]", "## [2.0.0]\n\n- x\n\n## [1.1.0]");
        let want = MD.replace(
            "## [1.1.0]",
            "### Fixed\n\n- f\n\n## [2.0.0]\n\n- x\n\n## [1.2.0]\n\n- y\n\n## [1.1.0]",
        );
        assert_eq!(sec(MD, &ours, &theirs), Some(want.clone()));
        assert_eq!(sec(MD, &theirs, &ours), Some(want.clone()));
        all_merges(MD, &ours, &theirs, &want, &want);
    }

    #[test]
    fn both_add_subsections_ours_first_then_releases() {
        let ours = MD.replace(
            "## [1.1.0]",
            "### Fixed\n\n- f\n\n## [1.2.0]\n\n- y\n\n## [1.1.0]",
        );
        let theirs = MD.replace(
            "## [1.1.0]",
            "### Changed\n\n- c2\n\n## [2.0.0]\n\n- x\n\n## [1.1.0]",
        );
        let want = MD.replace(
            "## [1.1.0]",
            "### Fixed\n\n- f\n\n### Changed\n\n- c2\n\n## [2.0.0]\n\n- x\n\n## [1.2.0]\n\n- y\n\n## [1.1.0]",
        );
        assert_eq!(sec(MD, &ours, &theirs), Some(want));
    }

    #[test]
    fn subsection_never_ends_up_under_the_wrong_release() {
        let ours = MD.replace("## [1.1.0]", "## [1.2.0]\n\n- y\n\n## [1.1.0]");
        let theirs = MD.replace(
            "## [1.1.0]",
            "### Changed\n\n- c2\n\n## Next\n\n- n\n\n## [1.1.0]",
        );
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            if let Some(got) = sec(MD, o, t) {
                let (l, h) = (split(&got), headings(&split(&got)));
                let levels = Levels::new(&[&h]);
                let keys: Vec<String> = sections(&got, &l, h, &levels)
                    .unwrap()
                    .into_iter()
                    .map(|s| s.key)
                    .collect();
                assert!(
                    keys.iter()
                        .any(|k| k == "Changelog\u{1f}[Unreleased]\u{1f}Changed"),
                    "{keys:?}"
                );
            }
        }
    }
}
