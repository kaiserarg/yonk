//! Merge of one unit both sides changed where the line merge conflicts only
//! because both sides changed its decorator lines (`@cache`, `@retry(3)`,
//! `@Injectable()`): say ours added `@cache` and theirs `@login_required`
//! right above the same `def`. A line merge sees two insertions at the same
//! place and conflicts.
//!
//! Each version is taken apart into its *head* (blank and comment lines
//! before the first code line), its *decorators* (the run of `@...`
//! decorators that starts there, each one line or, when its brackets or a
//! string stay open at the end of the line, the lines up to where they
//! close: `@Component({\n  selector: 'x',\n})` is one decorator) and its
//! *body* (the rest: the definition). The
//! heads must merge trivially (one side changed it, or both the same way),
//! the bodies must line-merge cleanly, and the decorators are merged as an
//! ordered set: the base decorators both sides kept, in base order, with
//! each side's additions in the place it put them (ours' first, then
//! theirs', where both added at the same place); a decorator both sides
//! added appears once.
//!
//! Anything in doubt returns `None` and the caller keeps the line merge's
//! conflict: an unbalanced decorator (one that never closes before the
//! definition, or closes a bracket it never opened), a decorator listed twice,
//! base decorators reordered by a side, a decorator both sides added at
//! different places or in a different order, and a base decorator both
//! sides dropped while either put something else in its place (one side
//! removed it, the other edited it, or both edited it differently), decorators
//! whose names (`@retry` in `@retry(3)`) shared with base come out in a
//! different order than a side put them, and a result that stacks more calls
//! to one decorator name than either side had (both sides adding `@retry(3)`
//! and `@retry(5)`).

use super::{line, line_merge};
use crate::matching::{EntityChange, Sources};
use crate::{Entity, Language};

/// The languages whose decorators this merges. Elsewhere (Java
/// annotations) the order and combination carry more meaning, and the line
/// merge's conflict stands.
const LANGUAGES: [Language; 4] = [
    Language::Python,
    Language::TypeScript,
    Language::Tsx,
    Language::JavaScript,
];

/// A version of the unit taken apart: `head` + `decorators` + `body`.
struct Parts<'a> {
    head: &'a str,
    decorators: Vec<&'a str>,
    body: &'a str,
}

/// Merge `texts` (base, ours, theirs) of one unit when only the decorators
/// keep the line merge from being clean. `Some` only for a clean result.
pub(super) fn merge(texts: [&str; 3], opts: &line::MergeOptions, lang: Language) -> Option<String> {
    if !LANGUAGES.contains(&lang) {
        return None;
    }
    let python = lang == Language::Python;
    let [b, o, t] = [
        parts(texts[0], python)?,
        parts(texts[1], python)?,
        parts(texts[2], python)?,
    ];
    if b.decorators == o.decorators || b.decorators == t.decorators {
        // One side left the decorators alone: the conflict is elsewhere.
        return None;
    }
    let head = pick(b.head, o.head, t.head)?;
    let body = line_merge(b.body, o.body, t.body, opts);
    if !body.is_clean() {
        return None;
    }
    let decorators = merge_decorators(&b.decorators, &o.decorators, &t.decorators)?;
    let mut out = String::with_capacity(
        head.len() + decorators.iter().map(|d| d.len()).sum::<usize>() + body.text.len(),
    );
    out.push_str(head);
    decorators.iter().for_each(|d| out.push_str(d));
    out.push_str(&body.text);
    Some(out)
}

/// Whether a side's added definition took over a decorator (annotation,
/// attribute) that the other side deleted, or that another definition the
/// other side added took over too: ours adds a method between `@Test` and
/// `size()`, so `@Test` is now the first line of the new method, and theirs
/// deletes `@Test`, or adds its own method there. By units both sides took it
/// off `size()` and each new method brings it along, clean: a deleted line is
/// back, or one line is written twice. By lines the edits touch. Where both
/// sides added the same definition, its own merge settles it: not a clash.
/// Nor can the units show it when both sides deleted the definition itself
/// but kept its decorator, over two different ones (see [`taken_from_deleted`]).
pub(super) fn taken_over_twice_or_deleted(
    lang: Language,
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
) -> bool {
    let sources = [src.base, src.ours, src.theirs];
    let of = |version: usize, index: Option<usize>| -> Option<Vec<&str>> {
        let span = units[version].get(index?)?.span.clone();
        Some(leading(sources[version].get(span)?, lang))
    };
    // The base unit of each unit of a side; built only when needed.
    let origins = |version: usize| -> Vec<Option<usize>> {
        let mut out = vec![None; units[version].len()];
        for c in changes {
            let side = if version == 1 { &c.ours } else { &c.theirs };
            if let Some(slot) = side.index.and_then(|i| out.get_mut(i)) {
                *slot = c.base;
            }
        }
        out
    };
    let mut sides: Option<[Vec<Option<usize>>; 2]> = None;
    let clash = changes.iter().any(|c| {
        if !c.ours.change.is_changed() || !c.theirs.change.is_changed() {
            return false;
        }
        let (Some(b), Some(o), Some(t)) =
            (of(0, c.base), of(1, c.ours.index), of(2, c.theirs.index))
        else {
            return false;
        };
        let mut lost = b;
        lost.retain(|d| !o.contains(d) && !t.contains(d));
        if lost.is_empty() {
            return false;
        }
        let sides = sides.get_or_insert_with(|| [origins(1), origins(2)]);
        // Which of the units a side put right above this one took `d` over:
        // one it added, or the nearest other one if it moved there.
        let taken = |version: usize, index: Option<usize>, d: &str| {
            let above = c.base.and_then(|i| i.checked_sub(1));
            for i in (0..index.unwrap_or(0)).rev() {
                let origin = sides[version - 1].get(i).copied().flatten();
                if origin.is_some() && origin == above {
                    return None;
                }
                let has = |v, i| of(v, i).is_some_and(|all| all.contains(&d));
                if has(version, Some(i)) && !has(0, origin) {
                    return Some(i);
                }
                if origin.is_some() {
                    return None;
                }
            }
            None
        };
        lost.iter().any(
            |d| match (taken(1, c.ours.index, d), taken(2, c.theirs.index, d)) {
                (None, None) => false,
                (Some(o), Some(t)) => !changes
                    .iter()
                    .any(|c| c.ours.index == Some(o) && c.theirs.index == Some(t)),
                _ => true,
            },
        )
    });
    clash || taken_from_deleted(changes, units, of)
}

/// Whether both sides deleted a definition but kept one of its decorators,
/// each over another definition: ours replaced `f` in `@one def f` by `a`,
/// and theirs deleted only `def f`, so that `@one` is now the first line of
/// the `g` below it. By units each side just changed its own definition, and
/// the one line is written over both. `of` gives the decorators of a unit of
/// a version.
fn taken_from_deleted<'a>(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    of: impl Fn(usize, Option<usize>) -> Option<Vec<&'a str>>,
) -> bool {
    let mut deleted = changes
        .iter()
        .filter(|c| c.ours.index.is_none() && c.theirs.index.is_none())
        .filter_map(|c| Some((c.base?, of(0, c.base)?)))
        .filter(|(_, decorators)| !decorators.is_empty())
        .peekable();
    if deleted.peek().is_none() {
        return false;
    }
    // For each side: the base unit of each of its units, and the other way
    // round.
    let pairs = [1, 2].map(|version: usize| {
        let mut origins = vec![None; units[version].len()];
        let mut places = vec![None; units[0].len()];
        for c in changes {
            let side = if version == 1 { &c.ours } else { &c.theirs };
            if let (Some(b), Some(i)) = (c.base, side.index) {
                if let (Some(origin), Some(place)) = (origins.get_mut(i), places.get_mut(b)) {
                    (*origin, *place) = (Some(b), Some(i));
                }
            }
        }
        (origins, places)
    });
    let count = |version: usize, index: Option<usize>, d: &str| {
        of(version, index).map_or(0, |all| all.iter().filter(|x| **x == d).count())
    };
    // The units that stand where base unit `b` was and have `d` once more
    // than before: the ones a side added there, and the next one it kept.
    let takers = |version: usize, b: usize, d: &str| -> Vec<usize> {
        let (origins, places) = &pairs[version - 1];
        let above = places[..b].iter().rev().find_map(|place| *place);
        let mut out = Vec::new();
        for (i, origin) in origins.iter().enumerate().skip(above.map_or(0, |i| i + 1)) {
            if count(version, Some(i), d) > count(0, *origin, d) {
                out.push(i);
            }
            if origin.is_some() {
                break;
            }
        }
        out
    };
    deleted.any(|(b, decorators)| {
        decorators.iter().any(|d| {
            let ours = takers(1, b, d);
            if ours.is_empty() {
                return false;
            }
            let theirs = takers(2, b, d);
            // Over the same definition in both, its own merge settles it.
            !theirs.is_empty()
                && !changes.iter().any(|c| {
                    c.ours.index.is_some_and(|i| ours.contains(&i))
                        && c.theirs.index.is_some_and(|i| theirs.contains(&i))
                })
        })
    })
}

/// Whether the trimmed line `code`, above a definition, starts a decorator,
/// annotation or attribute.
pub(super) fn starts_one(code: &str, lang: Language) -> bool {
    code.starts_with('@')
        || (lang != Language::Python && code.starts_with("#["))
        || (lang.name() == "csharp" && code.starts_with('['))
}

/// The decorators, annotations and attributes above the definition in
/// `unit`, trimmed, comments between them left out. One that never closes
/// ends the list.
fn leading(unit: &str, lang: Language) -> Vec<&str> {
    let python = lang == Language::Python;
    let mut out = Vec::new();
    let mut open: Option<(usize, Scan)> = None;
    let mut at = 0;
    for l in unit.split_inclusive('\n') {
        let start = at;
        at += l.len();
        let code = l.trim();
        let (start, mut scan) = match open.take() {
            Some(open) => open,
            None if starts_one(code, lang) => (start, Scan::new(python)),
            None if code.is_empty() || is_comment(code) => continue,
            None => break,
        };
        if scan.line(l).is_none() {
            break;
        }
        if scan.closed() {
            out.extend(unit.get(start..at).map(str::trim));
        } else {
            open = Some((start, scan));
        }
    }
    out
}

/// The 3-way merge of a value that only one side may change.
fn pick<'a>(b: &'a str, o: &'a str, t: &'a str) -> Option<&'a str> {
    if o == t || t == b {
        Some(o)
    } else if o == b {
        Some(t)
    } else {
        None
    }
}

/// Take `text` apart; `None` when a decorator does not close where a line
/// ends before the definition, or nothing follows the decorators. `python`
/// picks the comment syntax (`#`, else `//` and `/* */`).
fn parts(text: &str, python: bool) -> Option<Parts<'_>> {
    let mut at = 0;
    let mut head_end = None;
    let mut decorators = Vec::new();
    // The decorator being read: its start and its scanner, while open.
    let mut open: Option<(usize, Scan)> = None;
    for l in text.split_inclusive('\n') {
        let code = l.trim();
        if let Some((start, scan)) = open.as_mut() {
            scan.line(l)?;
            at += l.len();
            if scan.closed() {
                decorators.push(text.get(*start..at)?);
                open = None;
            }
            continue;
        }
        if head_end.is_none() {
            if code.is_empty() || is_comment(code) {
                at += l.len();
                continue;
            }
            head_end = Some(at);
        }
        if !code.starts_with('@') {
            break;
        }
        let mut scan = Scan::new(python);
        scan.line(l)?;
        if scan.closed() {
            decorators.push(l);
        } else {
            open = Some((at, scan));
        }
        at += l.len();
    }
    if open.is_some() {
        return None; // Never closed.
    }
    let head = text.get(..head_end?)?;
    let body = text.get(at..)?;
    if body.trim().is_empty() {
        return None;
    }
    Some(Parts {
        head,
        decorators,
        body,
    })
}

fn is_comment(code: &str) -> bool {
    ["#", "//", "/*", "*"].iter().any(|p| code.starts_with(p))
}

/// Reads a decorator line by line: bracket depth (never below zero), the
/// string or block comment it is in, and whether its last line ends in a
/// line continuation. Strings: `'`, `"` and their triple forms, and TS/JS
/// template literals (whose `${..}` count as text: stricter, never looser).
pub(super) struct Scan {
    python: bool,
    depth: usize,
    /// The quote of the string the scan is in (`"""` for a triple one).
    string: Option<&'static [u8]>,
    block_comment: bool,
    continued: bool,
    /// Whether the decorator can be over, so that a word now is code.
    ended: bool,
    /// How many `<` of a decorator's type arguments (`@a<B, C>()`) are open.
    angles: usize,
    code: bool,
}

impl Scan {
    pub(super) fn new(python: bool) -> Self {
        Scan {
            python,
            depth: 0,
            string: None,
            block_comment: false,
            continued: false,
            ended: false,
            angles: 0,
            code: false,
        }
    }

    /// Whether the definition itself starts on a line read: the
    /// `fn f() {` in `#[test] fn f() {`. Never in Python, whose decorators
    /// have their lines to themselves.
    pub(super) fn reached_code(&self) -> bool {
        self.code
    }

    /// Whether the last line read ends in a string, which the next one is
    /// then part of.
    pub(super) fn in_string(&self) -> bool {
        self.string.is_some()
    }

    /// Note what the byte `c` outside all brackets says about where the
    /// decorator ends. More decorators can follow it on the same line.
    fn outside(&mut self, c: u8) {
        match c {
            b'{' => self.code = true,
            b'@' | b'#' | b'.' => self.ended = false,
            b'(' | b'[' => {}
            b'<' if !self.ended => self.angles += 1,
            b'>' if self.angles > 0 => self.angles -= 1,
            _ if self.angles > 0 => {}
            _ if c.is_ascii_whitespace() => self.ended = true,
            _ => self.code |= self.ended,
        }
    }

    /// Whether the decorator ends with the last line read.
    pub(super) fn closed(&self) -> bool {
        self.depth == 0 && self.string.is_none() && !self.block_comment && !self.continued
    }

    /// Read one line; `None` when it closes a bracket that is not open, or
    /// a one-quote string runs past it.
    pub(super) fn line(&mut self, line: &str) -> Option<()> {
        const QUOTES: [&[u8]; 5] = [b"\"\"\"", b"'''", b"\"", b"'", b"`"];
        let b = line.as_bytes();
        let mut i = 0;
        self.continued = false;
        while i < b.len() {
            let rest = &b[i..];
            if self.block_comment {
                match rest.windows(2).position(|w| w == b"*/") {
                    Some(n) => {
                        self.block_comment = false;
                        i += n + 2;
                        continue;
                    }
                    None => break,
                }
            }
            if let Some(q) = self.string {
                if rest[0] == b'\\' {
                    i += 2;
                } else if rest.starts_with(q) {
                    self.string = None;
                    i += q.len();
                } else {
                    i += 1;
                }
                continue;
            }
            match rest[0] {
                b'#' if self.python => break,
                b'/' if !self.python && rest.starts_with(b"//") => break,
                b'/' if !self.python && rest.starts_with(b"/*") => {
                    self.block_comment = true;
                    i += 2;
                    continue;
                }
                c if self.depth == 0 && !self.python => self.outside(c),
                _ => {}
            }
            match rest[0] {
                b'(' | b'[' | b'{' => self.depth += 1,
                b')' | b']' | b'}' => {
                    self.depth = self.depth.checked_sub(1)?;
                    self.ended |= self.depth == 0;
                }
                b'\\' if rest[1..].iter().all(u8::is_ascii_whitespace) => {
                    self.continued = true;
                    break;
                }
                _ => {
                    let q = QUOTES
                        .iter()
                        .find(|q| rest.starts_with(q) && (self.python || q.len() == 1));
                    if let Some(&q) = q {
                        self.string = Some(q);
                        i += q.len();
                        continue;
                    }
                }
            }
            i += 1;
        }
        // Only triple-quoted strings and template literals span lines.
        if matches!(self.string, Some(b"\"" | b"'")) {
            return None;
        }
        Some(())
    }
}

fn has_duplicates(list: &[&str]) -> bool {
    list.iter().enumerate().any(|(i, d)| list[..i].contains(d))
}

/// Merge the decorator lists as an ordered set (see the module docs).
fn merge_decorators<'a>(b: &[&'a str], o: &[&'a str], t: &[&'a str]) -> Option<Vec<&'a str>> {
    // Prefer ours first in a shared gap. An edited decorator can lose
    // its anchor, leaving only the opposite order consistent with both sides.
    ordered(b, o, t).or_else(|| ordered(b, t, o))
}

fn ordered<'a>(b: &[&'a str], o: &[&'a str], t: &[&'a str]) -> Option<Vec<&'a str>> {
    if has_duplicates(b) || has_duplicates(o) || has_duplicates(t) {
        return None;
    }
    // Base decorators both sides kept, which must stay in base order.
    let anchors: Vec<&str> = b
        .iter()
        .copied()
        .filter(|d| o.contains(d) && t.contains(d))
        .collect();
    let kept = |side: &[&'a str]| -> Vec<&'a str> {
        side.iter()
            .copied()
            .filter(|d| anchors.contains(d))
            .collect()
    };
    if kept(o) != anchors || kept(t) != anchors {
        return None;
    }
    let (ours_gaps, theirs_gaps) = (gaps(o, b, &anchors), gaps(t, b, &anchors));
    // A decorator both sides added must be in the same gap.
    for (i, g) in ours_gaps.iter().enumerate() {
        for d in g {
            let elsewhere = theirs_gaps
                .iter()
                .enumerate()
                .any(|(j, h)| j != i && h.contains(d));
            if elsewhere {
                return None;
            }
        }
    }
    // A base decorator both sides dropped: fine only if neither put
    // something else in its gap, or both put the same thing there.
    let mut gap = 0;
    for d in b {
        if anchors.contains(d) {
            gap += 1;
        } else if !o.contains(d)
            && !t.contains(d)
            && ours_gaps[gap] != theirs_gaps[gap]
            && !(ours_gaps[gap].is_empty() && theirs_gaps[gap].is_empty())
        {
            return None;
        }
    }
    let mut out = Vec::with_capacity(o.len() + t.len());
    for (i, (og, tg)) in ours_gaps.iter().zip(&theirs_gaps).enumerate() {
        out.extend(merge_gap(og, tg)?);
        if let Some(a) = anchors.get(i) {
            out.push(*a);
        }
    }
    // Text anchors disappear when arguments change. Check the remaining
    // order by name too, and never create a stack of calls to the same
    // decorator longer than either input's stack.
    fn names<'a>(list: &[&'a str]) -> Vec<&'a str> {
        list.iter()
            .map(|d| {
                d.trim()
                    .split_once('(')
                    .map_or(d.trim(), |(name, _)| name.trim_end())
            })
            .collect()
    }
    let merged = names(&out);
    let sides = [names(o), names(t)];
    for name in &merged {
        let count = |list: &[&str]| list.iter().filter(|n| *n == name).count();
        if count(&merged) > count(&sides[0]).max(count(&sides[1])) {
            return None;
        }
    }
    for side in &sides {
        if merged
            .iter()
            .filter(|n| side.contains(n))
            .ne(side.iter().filter(|n| merged.contains(n)))
        {
            return None;
        }
    }
    Some(out)
}

/// The decorators `side` added (not in `base`), split by the anchors around
/// them: `anchors.len() + 1` gaps.
fn gaps<'a>(side: &[&'a str], base: &[&'a str], anchors: &[&'a str]) -> Vec<Vec<&'a str>> {
    let mut out = vec![Vec::new()];
    for d in side {
        if anchors.contains(d) {
            out.push(Vec::new());
        } else if !base.contains(d) {
            if let Some(g) = out.last_mut() {
                g.push(*d);
            }
        }
    }
    out
}

/// Merge the additions of both sides in one gap: the ones both added must
/// come in the same order; before each of them, and at the end, ours' own
/// additions come first, then theirs'.
fn merge_gap<'a>(o: &[&'a str], t: &[&'a str]) -> Option<Vec<&'a str>> {
    let common_o: Vec<&str> = o.iter().copied().filter(|d| t.contains(d)).collect();
    let common_t: Vec<&str> = t.iter().copied().filter(|d| o.contains(d)).collect();
    if common_o != common_t {
        return None;
    }
    let mut out = Vec::with_capacity(o.len() + t.len());
    let (mut oi, mut ti) = (0, 0);
    for c in common_o.iter().map(Some).chain([None]) {
        while oi < o.len() && Some(&o[oi]) != c {
            out.push(o[oi]);
            oi += 1;
        }
        while ti < t.len() && Some(&t[ti]) != c {
            out.push(t[ti]);
            ti += 1;
        }
        if let Some(c) = c {
            out.push(*c);
            oi += 1;
            ti += 1;
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(b: &str, o: &str, t: &str) -> Option<String> {
        merge([b, o, t], &line::MergeOptions::default(), Language::Python)
    }

    const DEF: &str = "def f(x):\n    return x\n";

    fn with(decorators: &[&str]) -> String {
        let mut s: String = decorators.iter().map(|d| format!("{d}\n")).collect();
        s.push_str(DEF);
        s
    }

    #[test]
    fn ordered_set_merge() {
        // (base, ours, theirs, merged or None for a conflict)
        type Case<'a> = (
            &'a [&'a str],
            &'a [&'a str],
            &'a [&'a str],
            Option<&'a [&'a str]>,
        );
        let cases: &[Case] = &[
            (
                &["@a", "@b"],
                &["@a(1)", "@b"],
                &["@a", "@b(2)"],
                Some(&["@a(1)", "@b(2)"]),
            ),
            (&[], &["@d3(v22)"], &["@d3(\n    v32,\n)"], None),
            (&["@a", "@c"], &["@a(2)", "@c"], &["@c", "@a"], None),
            (&["@a"], &["@a(2)"], &["@b", "@a"], Some(&["@b", "@a(2)"])),
            // Both add different decorators: ours', then theirs'.
            (&[], &["@a"], &["@b"], Some(&["@a", "@b"])),
            // Kept base decorator stays in place, additions around it.
            (
                &["@r"],
                &["@a", "@r"],
                &["@r", "@b"],
                Some(&["@a", "@r", "@b"]),
            ),
            (
                &["@r"],
                &["@r", "@a"],
                &["@r", "@b"],
                Some(&["@r", "@a", "@b"]),
            ),
            // The same decorator added on both sides appears once.
            (&[], &["@c", "@a"], &["@c"], Some(&["@c", "@a"])),
            (&[], &["@c"], &["@t", "@c"], Some(&["@t", "@c"])),
            // Both added the same ones in a different order.
            (&[], &["@a", "@b"], &["@b", "@a"], None),
            // Both added the same one at different places.
            (&["@r"], &["@a", "@r"], &["@r", "@a", "@b"], None),
            // One side removes a decorator the other edits.
            (&["@retry(3)"], &[], &["@retry(5)"], None),
            (&["@retry(3)"], &["@retry(5)"], &[], None),
            (&["@cache"], &[], &["@lru_cache(8)"], None),
            // Both edit it differently.
            (&["@retry(3)"], &["@retry(4)"], &["@retry(5)"], None),
            // Both remove it, one side adds elsewhere.
            (&["@r", "@k"], &["@k", "@a"], &["@k"], Some(&["@k", "@a"])),
            // One side removes it, the other adds a new one.
            (
                &["@r", "@k"],
                &["@k"],
                &["@r", "@k", "@b"],
                Some(&["@k", "@b"]),
            ),
            // A side reorders base decorators.
            (&["@r", "@k"], &["@k", "@r"], &["@r", "@k", "@b"], None),
            // A duplicate decorator.
            (&[], &["@a", "@a"], &["@b"], None),
        ];
        for &(b, o, t, want) in cases {
            let got = run(&with(b), &with(o), &with(t));
            assert_eq!(got, want.map(with), "{b:?} {o:?} {t:?}");
        }
    }

    #[test]
    fn body_must_merge_clean() {
        let b = "def f(x):\n    return x\n";
        let o = "@a\ndef f(x):\n    return x + 1\n";
        let t = "@b\ndef f(x):\n    return x + 2\n";
        assert_eq!(run(b, o, t), None);
        // A clean body merge is kept.
        let b = "def f(x):\n    y = x\n    z = y\n    w = z\n    return w\n";
        let o = "@a\ndef f(x):\n    y = x + 1\n    z = y\n    w = z\n    return w\n";
        let t = "@b\ndef f(x):\n    y = x\n    z = y\n    w = z\n    return -w\n";
        assert_eq!(
            run(b, o, t).as_deref(),
            Some("@a\n@b\ndef f(x):\n    y = x + 1\n    z = y\n    w = z\n    return -w\n")
        );
    }

    #[test]
    fn head_and_doubtful_shapes() {
        // Leading blank lines and comments are kept.
        let b = "\n# doc\ndef f(x):\n    return x\n";
        let o = "\n# doc\n@a\ndef f(x):\n    return x\n";
        let t = "\n# doc\n@b\ndef f(x):\n    return x\n";
        assert_eq!(
            run(b, o, t).as_deref(),
            Some("\n# doc\n@a\n@b\ndef f(x):\n    return x\n")
        );
        // Both changed the head differently.
        let o2 = "\n# ours\n@a\ndef f(x):\n    return x\n";
        let t2 = "\n# theirs\n@b\ndef f(x):\n    return x\n";
        assert_eq!(run(b, o2, t2), None);
        // A decorator that never closes before the definition.
        let o = "@a(\n    1,\ndef f(x):\n    return x\n";
        let t = "@b\ndef f(x):\n    return x\n";
        assert_eq!(run(DEF, o, t), None);
        // A decorator on the definition's own line (TS).
        let b = "class C {}\n";
        let o = "@a() class C {}\n";
        let t = "@b() class C {}\n";
        assert_eq!(run(b, o, t), None);
        // Only one side changed decorators: not this merge's business.
        assert_eq!(run(DEF, &with(&["@a"]), DEF), None);
        // Only Python and TS/JS.
        let opts = line::MergeOptions::default();
        let (o, t) = (with(&["@a"]), with(&["@b"]));
        assert!(merge([DEF, &o, &t], &opts, Language::Go).is_none());
        assert!(merge([DEF, &o, &t], &opts, Language::TypeScript).is_some());
        // Nothing but decorators.
        assert_eq!(run("", "@a\n", "@b\n"), None);
    }

    /// Bead yonk-xuun: a decorator spanning lines is one item.
    #[test]
    fn multi_line_decorators_are_single_items() {
        let multi = "@a(\n    1,\n    'x)',  # (\n)";
        // (base, ours, theirs, merged or None for a conflict)
        type Case<'a> = (
            &'a [&'a str],
            &'a [&'a str],
            &'a [&'a str],
            Option<&'a [&'a str]>,
        );
        let edited = "@a(\n    2,\n    'x)',  # (\n)";
        let other = "@a(\n    1,\n    'y',\n)";
        let cases: &[Case] = &[
            // Ours adds a multi-line one, theirs a one-line one.
            (&[], &[multi], &["@b"], Some(&[multi, "@b"])),
            (&[], &["@b"], &[multi], Some(&["@b", multi])),
            // Kept on both sides, additions around it.
            (
                &[multi],
                &["@c", multi],
                &[multi, "@b"],
                Some(&["@c", multi, "@b"]),
            ),
            // Both add the same one: once.
            (&[], &[multi, "@c"], &[multi], Some(&[multi, "@c"])),
            // One side edits a line of it, the other adds a decorator.
            (&[multi], &[edited], &[multi, "@b"], Some(&[edited, "@b"])),
            // Both edit it differently, or one removes it as the other edits.
            (&[multi], &[edited], &[other], None),
            (&[multi], &[], &[edited, "@b"], None),
        ];
        for &(b, o, t, want) in cases {
            let got = run(&with(b), &with(o), &with(t));
            assert_eq!(got, want.map(with), "{b:?} {o:?} {t:?}");
        }
        // TS: an object literal argument, a template literal across lines,
        // and comments.
        let opts = line::MergeOptions::default();
        let class = "export class C {\n  x = 1;\n}\n";
        let component =
            "@Component({\n  selector: 'app-x', // ) closes nothing\n  template: `<p>\n    {{ x }}\n  </p>`,\n  /* ( */\n})\n";
        let o = format!("{component}{class}");
        let t = format!("@Injectable()\n{class}");
        assert_eq!(
            merge([class, &o, &t], &opts, Language::TypeScript),
            Some(format!("{component}@Injectable()\n{class}"))
        );
    }

    #[test]
    fn scan_reads_where_a_decorator_ends() {
        // (lines, python, closed after the last line; None: refused)
        let cases: &[(&[&str], bool, Option<bool>)] = &[
            (&["@a\n"], true, Some(true)),
            (&["@a(\n"], true, Some(false)),
            (&["@a(\n", "  1)\n"], true, Some(true)),
            (&["@a(')')\n"], true, Some(true)),
            (&["@a(\"(\")\n"], true, Some(true)),
            (&["@a('\\')')\n"], true, Some(true)),
            (&["@a(  # )\n"], true, Some(false)),
            (&["@a(  // )\n"], false, Some(false)),
            (&["@a(/* ) */)\n"], false, Some(true)),
            (&["@a(\"\"\"\n", ")\"\"\")\n"], true, Some(true)),
            (&["@a(`\n", ")`)\n"], false, Some(true)),
            (&["@a \\\n", "(1)\n"], true, Some(true)),
            (&["@a \\\n"], true, Some(false)),
            // Closes what it never opened.
            (&["@a)\n"], true, None),
            (&["@a(\n", "))\n"], true, None),
            // A one-quote string left open at the end of a line.
            (&["@a('x\n"], true, None),
            (&["@a(\"x\n"], false, None),
            // Not ASCII.
            (&["@a('é(', \"ü\")\n"], true, Some(true)),
        ];
        for &(lines, python, want) in cases {
            let mut scan = Scan::new(python);
            let got = lines
                .iter()
                .try_for_each(|l| scan.line(l))
                .map(|()| scan.closed());
            assert_eq!(got, want, "{lines:?}");
        }
    }

    #[test]
    fn scan_reads_where_the_definition_starts() {
        // (lines, python, whether the definition starts on them)
        let cases: &[(&[&str], bool, bool)] = &[
            (&["#[test]"], false, false),
            (&["#[test] // fn"], false, false),
            (&["#[test] fn f() {"], false, true),
            (&["#[test]fn f() {"], false, true),
            (&["#[test] #[cfg("], false, false),
            (&["#[cfg(", "test", ")]"], false, false),
            (&["#[cfg(", "test", ")] fn f() {"], false, true),
            (&["[A] [B("], false, false),
            (&["[A] class F {"], false, true),
            (&["@A (", "x = 1"], false, false),
            (&["@A({"], false, false),
            (&["@A void f("], false, true),
            (&["@A(1) @B("], false, false),
            (&["@A(1) F("], false, true),
            (&["@a.b<C, D>("], false, false),
            (&["@a().b("], false, false),
            (&["@a() /* x */ m<T>("], false, true),
            (&["@interface F {"], false, true),
            (&["@media {"], false, true),
            (&["@a if b else c("], true, false),
        ];
        for &(lines, python, want) in cases {
            let mut scan = Scan::new(python);
            lines.iter().try_for_each(|l| scan.line(l)).unwrap();
            assert_eq!(scan.reached_code(), want, "{lines:?}");
        }
    }
}
