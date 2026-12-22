//! Token-level merge of one statement both sides edited (bead yonk-ba6r,
//! class `compatible_same_statement` of docs/bench/SAME_ENTITY.md).
//!
//! When both sides change one line (a call, a `var` list) in different
//! tokens, say ours drops an argument and theirs fixes a typo in a string
//! argument of the same call, the line merge has to conflict: it sees two
//! different rewrites of one line. Here each conflict of the unit's line
//! merge (diff3 style, so its base lines are known) is merged again token by
//! token, and the unit merges cleanly only when every conflict does.
//!
//! The token merge is deliberately strict, because a false clean merge is
//! the worst bug Yonk can have:
//!
//! - a conflict must be one line in base, ours and theirs alike (one
//!   statement, with a bounded number of tokens): a conflict where a side
//!   adds, deletes or splits a line stays a conflict;
//! - a string literal or a comment is one token, so two edits inside one
//!   string conflict (except items both sides inserted into a list in that
//!   string, see `string_list`); an unterminated one (a template literal or docstring
//!   that runs past the conflict) gives up;
//! - matching trailing line comments with an extra `// …` or `# …` on one side
//!   take the longer one;
//! - an edit of ours and one of theirs must be separated by at least one base
//!   delimiter (`,`, `;` or a bracket) that neither side changed; edits that
//!   touch, overlap or sit in one expression (`a.b`, `a + b`) conflict,
//!   unless both sides made the very same edit;
//! - a word or literal one side removed must not be one the other side added
//!   (a rename on one side and a new use of the old name on the other);
//! - separate edits adding the same value conflict when moves or changed
//!   delimiter counts make a shared insertion ambiguous.
//!
//! Anything that does not qualify returns `None`, and the caller keeps its
//! line merge with the conflict.

use std::collections::HashSet;

use super::line;
use crate::Language;

mod string_list; // bead yonk-bfca

/// Conflict marker length used for the internal diff3 merge. Long enough
/// that real code does not start a line with it; inputs that do are refused.
const MARKER: usize = 32;

/// The most tokens of a conflict after the prefix a side shares with base:
/// bounds the quadratic token diff.
const MAX_TOKENS: usize = 400;

/// Merge `texts` (base, ours, theirs) of one unit whose line merge
/// conflicts. `Some` only when every conflict merges cleanly token by token.
pub(super) fn merge(texts: [&str; 3], opts: &line::MergeOptions, lang: Language) -> Option<String> {
    // Only the MVP languages, whose strings and comments the tokenizer
    // knows (Rust raw strings and lifetimes, for one, it does not).
    let known = [
        Language::TypeScript,
        Language::Tsx,
        Language::JavaScript,
        Language::Python,
        Language::Go,
    ];
    if !known.contains(&lang) {
        return None;
    }
    let [b, o, t] = texts;
    // The diff3 renderer ends a last line without newline with one; only
    // merge when the three agree on the final newline (add it, then drop it).
    let ends = texts.map(|s| s.is_empty() || s.ends_with('\n'));
    if ends[0] != ends[1] || ends[0] != ends[2] {
        return None;
    }
    let fix = |s: &str| {
        let mut s = s.to_owned();
        if !ends[0] {
            s.push('\n');
        }
        s
    };
    let (b, o, t) = (fix(b), fix(o), fix(t));
    let size_markers = ['<', '|', '=', '>'].map(|c| c.to_string().repeat(MARKER));
    let marked = |s: &str| {
        s.lines()
            .any(|l| size_markers.iter().any(|m| l.starts_with(m.as_str())))
    };
    if marked(&b) || marked(&o) || marked(&t) {
        return None;
    }
    let diff3 = line::MergeOptions {
        style: line::ConflictStyle::Diff3,
        marker_size: MARKER,
        ..*opts
    };
    let m = line::merge_lines_with_options(&b, &o, &t, &line::Labels::default(), &diff3);
    if m.is_clean() {
        return None;
    }
    let mut out = String::with_capacity(m.text.len());
    let mut lines = m.text.split_inclusive('\n');
    let is = |l: &str, c: usize| l.starts_with(size_markers[c].as_str());
    let mut merged = 0;
    while let Some(l) = lines.next() {
        if !is(l, 0) {
            if is(l, 1) || is(l, 2) || is(l, 3) {
                return None;
            }
            out.push_str(l);
            continue;
        }
        let mut parts: [Vec<&str>; 3] = Default::default();
        let mut part = 0; // ours, base, theirs
        loop {
            let l = lines.next()?;
            if is(l, 1) && part == 0 {
                part = 1;
            } else if is(l, 2) && part == 1 {
                part = 2;
            } else if is(l, 3) && part == 2 {
                break;
            } else if is(l, 0) || is(l, 1) || is(l, 2) || is(l, 3) {
                return None;
            } else {
                parts[part].push(l);
            }
        }
        let [po, pb, pt] = &parts;
        if pb.is_empty() || po.is_empty() || pt.is_empty() {
            return None;
        }
        // One line in base: one statement edited, none removed (a side
        // that deletes the next line while the other edits this one is an
        // overlap the line merge must keep). One line on each side too, or
        // on one side the same statement spread over more lines (bead
        // yonk-nbd5: an item added on a continuation line of a `var` list),
        // where no line break can end a statement.
        if pb.len() != 1 {
            return None;
        }
        match (po.len(), pt.len()) {
            (1, 1) => {}
            (_, 1) if one_statement(po, lang) => {}
            (1, _) if one_statement(pt, lang) => {}
            _ => return None,
        }
        let (pb, po, pt) = (pb.concat(), po.concat(), pt.concat());
        // Items both sides inserted into a list in one string (`string_list`).
        let text = merge_tokens(&pb, &po, &pt, lang, &out)
            .or_else(|| string_list::merge(&pb, &po, &pt, lang))?;
        out.push_str(&text);
        merged += 1;
    }
    if merged != m.conflicts {
        return None;
    }
    if !ends[0] {
        out.pop()?;
    }
    Some(out)
}

/// Whether `lines` (two or more) are one statement spread over them: no
/// line before the last ends a statement, and no `;` ends one inside.
///
/// In TS/JS and Go a line may only end, before its line break, with `,`, an
/// opening bracket or an operator (not `++` or `--`): after those neither
/// JS's automatic semicolon insertion nor Go's semicolon rule can end the
/// statement there. In Python the line break must be inside brackets (or
/// after a `\`). A comment at the end of a line, a string or comment that
/// spans lines, and a `;` anywhere but at the very end all give up.
fn one_statement(lines: &[&str], lang: Language) -> bool {
    if lines.len() < 2 {
        return false;
    }
    let python = lang == Language::Python;
    let mut depth = 0i64;
    for (i, line) in lines.iter().enumerate() {
        let Some(toks) = tokens(line, lang) else {
            return false;
        };
        let code: Vec<&str> = toks
            .iter()
            .filter(|t| t.1 != Kind::Space)
            .map(|t| t.0)
            .collect();
        let last_line = i + 1 == lines.len();
        for (k, tok) in code.iter().enumerate() {
            match *tok {
                "(" | "[" | "{" => depth += 1,
                ")" | "]" | "}" => depth -= 1,
                ";" if !(last_line && k + 1 == code.len()) => return false,
                _ => {}
            }
            if depth < 0 {
                return false;
            }
        }
        if last_line {
            break;
        }
        let Some(end) = code.last() else {
            return false;
        };
        let comment = end.starts_with('#') || end.starts_with("//") || end.starts_with("/*");
        if comment {
            return false;
        }
        let continues = if python {
            depth > 0 || *end == "\\"
        } else {
            let op = end.chars().all(|c| "+-*/%=<>!&|^~?:".contains(c));
            matches!(*end, "," | "(" | "[" | "{" | ".")
                || (op && !end.ends_with("++") && !end.ends_with("--"))
        };
        if !continues {
            return false;
        }
    }
    true
}

/// What a token is, for the separation and rename rules.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Space,
    Word,
    /// `,` `;` or a bracket: what separates list items and statements.
    Delim,
    Other,
}

/// Split `s` into tokens: runs of whitespace, words (identifiers and
/// numbers), whole string literals, whole comments, runs of operator
/// characters and single punctuation. `None` on an unterminated string or
/// comment.
fn tokens(s: &str, lang: Language) -> Option<Vec<(&str, Kind)>> {
    let python = lang == Language::Python;
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let c = rest.chars().next()?;
        let (len, kind) = if c.is_whitespace() {
            (span(rest, char::is_whitespace), Kind::Space)
        } else if c.is_alphanumeric() || c == '_' || c == '$' {
            let word = |ch: char| ch.is_alphanumeric() || ch == '_' || ch == '$';
            (span(rest, word), Kind::Word)
        } else if (python && c == '#') || rest.starts_with("//") {
            (rest.find('\n').unwrap_or(rest.len()), Kind::Other)
        } else if !python && rest.starts_with("/*") {
            (rest[2..].find("*/")? + 4, Kind::Other)
        } else if python && (rest.starts_with("\"\"\"") || rest.starts_with("'''")) {
            (rest[3..].find(&rest[..3])? + 6, Kind::Other)
        } else if c == '"' || c == '\'' || c == '`' {
            (string(bytes, i)?, Kind::Other)
        } else if "+-*/%=<>!&|^~?:".contains(c) {
            (span(rest, |ch| "+-*/%=<>!&|^~?:".contains(ch)), Kind::Other)
        } else if ",;()[]{}".contains(c) {
            (1, Kind::Delim)
        } else {
            (c.len_utf8(), Kind::Other)
        };
        out.push((&s[i..i + len], kind));
        i += len;
    }
    Some(out)
}

/// Byte length of the leading run of `s` whose chars satisfy `f`.
fn span(s: &str, f: impl Fn(char) -> bool) -> usize {
    s.find(|c: char| !f(c)).unwrap_or(s.len())
}

/// Byte length of the string literal opening at `bytes[at]`. A `'` or `"`
/// string may not span lines; a backtick one may. `None` when unterminated.
fn string(bytes: &[u8], at: usize) -> Option<usize> {
    let quote = bytes[at];
    let mut i = at + 1;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 2,
            b'\n' if quote != b'`' => return None,
            c if c == quote => return Some(i + 1 - at),
            _ => i += 1,
        }
    }
    None
}

/// One side's edit: base tokens `a0..a1` became the side's `b0..b1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Hunk {
    a0: usize,
    a1: usize,
    b0: usize,
    b1: usize,
}

/// Hunks turning `a` into `b`, in order, from a longest common subsequence
/// of the tokens. `None` when what follows the common prefix is too long.
fn diff(a: &[(&str, Kind)], b: &[(&str, Kind)]) -> Option<Vec<Hunk>> {
    // Only the common prefix is trimmed: the table below then matches each
    // token as early as it can, so text a side appended after an edit (a new
    // list item) stays a hunk of its own, after the tokens it follows.
    let pre = a.iter().zip(b).take_while(|(x, y)| x.0 == y.0).count();
    let (am, bm) = (&a[pre..], &b[pre..]);
    if am.len() > MAX_TOKENS || bm.len() > MAX_TOKENS {
        return None;
    }
    let (n, m) = (am.len(), bm.len());
    // lcs[i][j]: LCS length of am[i..] and bm[j..].
    let w = m + 1;
    let mut lcs = vec![0u16; (n + 1) * w];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i * w + j] = if am[i].0 == bm[j].0 {
                lcs[(i + 1) * w + j + 1] + 1
            } else {
                lcs[(i + 1) * w + j].max(lcs[i * w + j + 1])
            };
        }
    }
    let mut hunks = Vec::new();
    let (mut i, mut j) = (0, 0);
    let mut open: Option<(usize, usize)> = None;
    while i < n || j < m {
        if i < n && j < m && am[i].0 == bm[j].0 && lcs[i * w + j] == lcs[(i + 1) * w + j + 1] + 1 {
            if let Some((a0, b0)) = open.take() {
                hunks.push(Hunk {
                    a0: a0 + pre,
                    a1: i + pre,
                    b0: b0 + pre,
                    b1: j + pre,
                });
            }
            i += 1;
            j += 1;
            continue;
        }
        open.get_or_insert((i, j));
        // On a tie, drop base's token before taking the side's: the side's
        // matching tokens then pair up with base's as early as they can.
        if j < m && (i == n || lcs[i * w + j + 1] > lcs[(i + 1) * w + j]) {
            j += 1;
        } else {
            i += 1;
        }
    }
    if let Some((a0, b0)) = open {
        hunks.push(Hunk {
            a0: a0 + pre,
            a1: n + pre,
            b0: b0 + pre,
            b1: m + pre,
        });
    }
    Some(hunks)
}

fn segments<'a>(comment: &'a str, opener: &str) -> Vec<&'a str> {
    comment
        .split(opener)
        .map(str::trim)
        .filter(|part| !part.is_empty())
        .collect()
}

/// True when theirs appended a second line comment, false when ours did.
fn comment_extension(
    b: &[(&str, Kind)],
    x: &[(&str, Kind)],
    y: &[(&str, Kind)],
    lang: Language,
) -> Option<bool> {
    let opener = if lang == Language::Python { "#" } else { "//" };
    let ((cx, _), px) = x.split_last()?;
    let ((cy, _), py) = y.split_last()?;
    if px != py || !cx.starts_with(opener) || !cy.starts_with(opener) {
        return None;
    }
    let theirs = cy.len() > cx.len();
    let (short, long) = if theirs { (*cx, *cy) } else { (*cy, *cx) };
    let rest = long.strip_prefix(short)?;
    if !rest.starts_with([' ', '\t']) || !rest.trim_start().starts_with(opener) {
        return None;
    }
    // Compare comment content independently of edits to adjacent whitespace.
    // A missing segment could be a deletion competing with a rewrite.
    let kept = segments(short, opener);
    if b.last().is_some_and(|(base, _)| {
        base.starts_with(opener) && segments(base, opener).len() > kept.len()
    }) {
        return None;
    }
    segments(long, opener).starts_with(&kept).then_some(theirs)
}

/// The line tokenizer cannot distinguish regexes from division, nested
/// templates, or escaped delimiters in Python triple-quoted strings.
fn unambiguous(text: &str, lang: Language) -> bool {
    match lang {
        Language::Go => !text.contains("\\`"),
        Language::Python => {
            !text.contains("\"\"\"")
                && !text.contains("'''")
                && !["r\"", "r'", "R\"", "R'"]
                    .iter()
                    .any(|pat| text.contains(pat))
        }
        _ => !text.contains('/') && !text.contains("${"),
    }
}

fn merge_tokens(
    base: &str,
    ours: &str,
    theirs: &str,
    lang: Language,
    prefix: &str,
) -> Option<String> {
    let b = tokens(base, lang)?;
    let o = tokens(ours, lang)?;
    let t = tokens(theirs, lang)?;
    let ho = diff(&b, &o)?;
    let ht = diff(&b, &t)?;
    let mut in_code = None;
    // Theirs' hunks that ours made too, the same way: taken once. One side
    // may instead extend the other's trailing line comment; take the longer.
    let mut same = vec![false; ht.len()];
    let mut take_theirs: Vec<Option<usize>> = vec![None; ho.len()];
    for (k, y) in ht.iter().enumerate() {
        for (i, x) in ho.iter().enumerate() {
            if x.a0 != y.a0 || x.a1 != y.a1 {
                continue;
            }
            let (ox, ty) = (&o[x.b0..x.b1], &t[y.b0..y.b1]);
            if ox == ty {
                same[k] = true;
                break;
            }
            let Some(theirs_longer) = comment_extension(&b[x.a0..x.a1], ox, ty, lang) else {
                continue;
            };
            let before_comment = |line: &str, toks: &[(&str, Kind)]| {
                let len: usize = toks.iter().map(|tok| tok.0.len()).sum();
                unambiguous(&line[..len], lang)
            };
            if *in_code
                .get_or_insert_with(|| unambiguous(prefix, lang) && tokens(prefix, lang).is_some())
                && before_comment(ours, &o[..x.b1 - 1])
                && before_comment(theirs, &t[..y.b1 - 1])
            {
                same[k] = true;
                if theirs_longer {
                    take_theirs[i] = Some(k);
                }
                break;
            }
        }
    }
    let ho_own: Vec<&Hunk> = ho
        .iter()
        .filter(|x| {
            !ht.iter()
                .zip(&same)
                .any(|(y, s)| *s && x.a0 == y.a0 && x.a1 == y.a1)
        })
        .collect();
    let ht_own: Vec<&Hunk> = ht
        .iter()
        .zip(&same)
        .filter(|(_, s)| !**s)
        .map(|(y, _)| y)
        .collect();
    // One side's edits may all be the other's too (both made one edit,
    // ours made another next to it): the result is then that other side.
    //
    // Every hunk of one side apart from every hunk of the other, by a base
    // delimiter (`,` `;` or a bracket) that neither touched: `a.b` edited to
    // `c.b` and to `a.d` is one expression, not two items.
    let apart = |x: &Hunk, y: &Hunk| {
        let (first, second) = if x.a0 <= y.a0 { (x, y) } else { (y, x) };
        first.a1 <= second.a0
            && b[first.a1..second.a0]
                .iter()
                .any(|tok| tok.1 == Kind::Delim)
    };
    for x in &ho {
        for (y, s) in ht.iter().zip(&same) {
            if *s && x.a0 == y.a0 && x.a1 == y.a1 {
                continue;
            }
            if !apart(x, y) {
                return None;
            }
        }
    }
    // A shared deletion can still be one half of a move. Count every
    // removal, but compare only additions we will apply independently.
    fn values<'a>(tokens: &[(&'a str, Kind)]) -> HashSet<&'a str> {
        tokens
            .iter()
            .filter(|x| x.1 == Kind::Word || x.0.starts_with(['"', '\'', '`']))
            .map(|x| x.0)
            .collect()
    }
    let delimiters = |tokens: &[(&str, Kind)]| tokens.iter().filter(|x| x.1 == Kind::Delim).count();
    let changes = |side: &[(&str, Kind)], all: &[Hunk], own: &[&Hunk]| {
        let mut removed = HashSet::new();
        let mut added = HashSet::new();
        let mut resized = HashSet::new();
        for h in all {
            let before = &b[h.a0..h.a1];
            let after = &side[h.b0..h.b1];
            let old = values(before);
            let new = values(after);
            removed.extend(old.difference(&new).map(|w| (*w).to_owned()));
            if own.contains(&h) {
                let changed = delimiters(before) != delimiters(after);
                for w in new.difference(&old) {
                    added.insert((*w).to_owned());
                    if changed {
                        resized.insert((*w).to_owned());
                    }
                }
            }
        }
        (removed, added, resized)
    };
    let (o_out, o_in, o_resized) = changes(&o, &ho, &ho_own);
    let (t_out, t_in, t_resized) = changes(&t, &ht, &ht_own);
    if !o_out.is_disjoint(&t_in) || !t_out.is_disjoint(&o_in) {
        return None;
    }
    // A shared insertion may look like two separate edits after a move
    // or deletion. Allow independent replacements such as two True flags.
    let moved = !o_out.is_disjoint(&o_in) || !t_out.is_disjoint(&t_in);
    if o_in
        .intersection(&t_in)
        .any(|w| moved || o_resized.contains(w) || t_resized.contains(w))
    {
        return None;
    }
    // Apply both sides' hunks to base, in base order.
    let mut all: Vec<(&Hunk, &[(&str, Kind)])> = ho
        .iter()
        .enumerate()
        .map(|(i, h)| match take_theirs[i] {
            Some(k) => (&ht[k], t.as_slice()),
            None => (h, o.as_slice()),
        })
        .collect();
    all.extend(ht_own.iter().map(|h| (*h, t.as_slice())));
    all.sort_by_key(|(h, _)| (h.a0, h.a1));
    let mut out = String::with_capacity(base.len() + ours.len().max(theirs.len()));
    let mut pos = 0;
    for (h, side) in all {
        if h.a0 < pos {
            return None;
        }
        b[pos..h.a0].iter().for_each(|x| out.push_str(x.0));
        side[h.b0..h.b1].iter().for_each(|x| out.push_str(x.0));
        pos = h.a1;
    }
    b[pos..].iter().for_each(|x| out.push_str(x.0));
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(lang: Language, b: &str, o: &str, t: &str) -> Option<String> {
        merge([b, o, t], &line::MergeOptions::default(), lang)
    }

    #[test]
    fn shared_deletions_and_ambiguous_insertions() {
        for (b, o, t) in [
            (
                "call(b0, b1x + b1y, b2, b3, b4)",
                "call(b1x + b1y, b2, b3, b4)",
                "call(b1x + b1y, b0, b2, b3, b4)",
            ),
            (
                "call(b0, b1, b2, b3, b4, b5)",
                "call(b1, shared, b2, b3, b4, b5)",
                "call(b0, b1, shared, b2, b3, b4, b5)",
            ),
            ("call(1, b, 's')", "call(1, b)", "call('s', b)"),
            (
                "call(a, b, c, d, e)",
                "call(b, c, d, e, a)",
                "call(b, c, d, e)",
            ),
            ("call(x, b, 'z')", "call(b, s, 'z')", "call(x, b, s)"),
            ("call(a, b, c)", "call(a, s, c)", "call(a, b, s, c)"),
        ] {
            for (x, y) in [(o, t), (t, o)] {
                assert_eq!(js(b, x, y), None, "{b} / {x} / {y}");
            }
        }
    }

    #[test]
    fn independent_flag_replacements() {
        assert_eq!(
            run(
                Language::Python,
                "f(p=False, q=False)",
                "f(p=True, q=False)",
                "f(p=False, q=True)"
            )
            .as_deref(),
            Some("f(p=True, q=True)")
        );
    }

    fn js(b: &str, o: &str, t: &str) -> Option<String> {
        run(Language::JavaScript, b, o, t)
    }

    /// Compatible edits of one statement merge; the table also checks the
    /// line merge conflicts on each, so the case is a real leftover.
    #[test]
    fn merges_compatible_edits_of_one_statement() {
        let cases: &[(&str, Language, &str, &str, &str, &str)] = &[
            (
                "chart.js: drop an argument, fix a typo in the string",
                Language::JavaScript,
                "f() {\n  notify('destory', [this, d]);\n}\n",
                "f() {\n  notify('destory', [this]);\n}\n",
                "f() {\n  notify('destroy', [this, d]);\n}\n",
                "f() {\n  notify('destroy', [this]);\n}\n",
            ),
            (
                "both make one edit, ours makes another",
                Language::JavaScript,
                "var a = require('../'), request = require('./support/http');\n",
                "var a = require('../'), request = require('supertest'), c = require('c');\n",
                "var a = require('../'), request = require('supertest');\n",
                "var a = require('../'), request = require('supertest'), c = require('c');\n",
            ),
            (
                "different arguments of one call",
                Language::TypeScript,
                "const x = f(a, b, c);\n",
                "const x = f(a2, b, c);\n",
                "const x = f(a, b, c3);\n",
                "const x = f(a2, b, c3);\n",
            ),
            (
                "python: keyword argument and callee",
                Language::Python,
                "def g():\n    return call(x, flag=True)\n",
                "def g():\n    return call2(x, flag=True)\n",
                "def g():\n    return call(x, flag=False)\n",
                "def g():\n    return call2(x, flag=False)\n",
            ),
            (
                "go: two items of one list, no final newline",
                Language::Go,
                "var xs = []int{1, 2, 3}",
                "var xs = []int{10, 2, 3}",
                "var xs = []int{1, 2, 30}",
                "var xs = []int{10, 2, 30}",
            ),
        ];
        for (name, lang, b, o, t, want) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t).as_deref(), Some(*want), "{name}");
        }
    }

    /// One side may extend the other's trailing line comment with another
    /// line comment. The merged statement takes the longer comment.
    #[test]
    fn merges_a_trailing_comment_one_side_extended() {
        let cases: &[(&str, Language, &str, &str, &str, &str)] = &[
            (
                "go: matching spaces",
                Language::Go,
                "f()\n",
                "f()  // a\n",
                "f()  // a // b\n",
                "f()  // a // b\n",
            ),
            (
                "go: theirs extends an added trailing comment",
                Language::Go,
                "func f() {\n\tdefer f.Close()\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
            ),
            (
                "go: both replace an old comment",
                Language::Go,
                "func f() {\n\tdefer f.Close() // old\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
                "func f() {\n\tdefer f.Close() //nolint:errcheck // why\n}\n",
            ),
            (
                "python: an extended noqa comment",
                Language::Python,
                "def f():\n    value = call()\n",
                "def f():\n    value = call()  # noqa: E501\n",
                "def f():\n    value = call()  # noqa: E501  # long URL\n",
                "def f():\n    value = call()  # noqa: E501  # long URL\n",
            ),
            (
                "go: theirs also edits an argument",
                Language::Go,
                "func f() {\n\tcheck(f, mode)\n}\n",
                "func f() {\n\tcheck(f, mode) //nolint:errcheck\n}\n",
                "func f() {\n\tcheck(f, other) //nolint:errcheck // why\n}\n",
                "func f() {\n\tcheck(f, other) //nolint:errcheck // why\n}\n",
            ),
        ];
        for (name, lang, b, o, t, want) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t).as_deref(), Some(*want), "{name}");
            assert_eq!(
                run(*lang, b, t, o).as_deref(),
                Some(*want),
                "{name} (swapped; ours is longer)"
            );
        }
    }

    /// Bead yonk-nbd5: one side spreads the statement over more lines (an
    /// item on a continuation line), the other edits a token apart from it.
    #[test]
    fn merges_a_statement_one_side_spread_over_lines() {
        let cases: &[(&str, Language, &str, &str, &str, &str)] = &[
            (
                "express 097cd0c shape: var list item on a continuation line",
                Language::JavaScript,
                "var a = require('a'), b = require('./b');\n",
                "var a = require('a'), b = require('./b'),\n  c = require('c');\n",
                "var a = require('a'), b = require('b2');\n",
                "var a = require('a'), b = require('b2'),\n  c = require('c');\n",
            ),
            (
                "call arguments split after a comma",
                Language::TypeScript,
                "const x = f(a, b, c);\n",
                "const x = f(a, b,\n  c, d);\n",
                "const x = f(a2, b, c);\n",
                "const x = f(a2, b,\n  c, d);\n",
            ),
            (
                "python: inside brackets",
                Language::Python,
                "def g():\n    return call(x, flag=True)\n",
                "def g():\n    return call(x,\n                flag=True, more=1)\n",
                "def g():\n    return call2(x, flag=True)\n",
                "def g():\n    return call2(x,\n                flag=True, more=1)\n",
            ),
            (
                "go: a list over two lines",
                Language::Go,
                "var xs = []int{1, 2, 3}\n",
                "var xs = []int{1, 2,\n\t3, 4}\n",
                "var xs = []int{10, 2, 3}\n",
                "var xs = []int{10, 2,\n\t3, 4}\n",
            ),
        ];
        for (name, lang, b, o, t, want) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t).as_deref(), Some(*want), "{name}");
            assert_eq!(
                run(*lang, b, t, o).as_deref(),
                Some(*want),
                "{name} (swapped)"
            );
        }
    }

    /// A multi-line side that adds a statement, or whose line break may end
    /// one, stays a conflict.
    #[test]
    fn refuses_spread_lines_that_may_add_a_statement() {
        let cases: &[(&str, Language, &str, &str, &str)] = &[
            (
                "a new statement on the next line",
                Language::JavaScript,
                "f(a, b);\n",
                "f(a, b);\ng(c);\n",
                "f(a2, b);\n",
            ),
            (
                "a line that ends a statement (ASI)",
                Language::JavaScript,
                "x = f(a, b);\n",
                "x = f(a, b)\ny = 2;\n",
                "x = f(a2, b);\n",
            ),
            (
                "a return before the break",
                Language::JavaScript,
                "return f(a, b);\n",
                "return\n  f(a, b, c);\n",
                "return f(a2, b);\n",
            ),
            (
                "a semicolon inside the spread lines",
                Language::JavaScript,
                "f(a, b);\n",
                "f(a,\n  b); g(c,\n  d);\n",
                "f(a2, b);\n",
            ),
            (
                "a comment at the end of a line",
                Language::JavaScript,
                "f(a, b);\n",
                "f(a, // why\n  b, c);\n",
                "f(a2, b);\n",
            ),
            (
                "python: a break outside brackets",
                Language::Python,
                "def g():\n    x = call(a, b)\n",
                "def g():\n    x = call(a, b),\n    y = 2\n",
                "def g():\n    x = call(a2, b)\n",
            ),
            (
                "go: a break after an identifier",
                Language::Go,
                "x := f(a, b)\n",
                "x := f(a, b)\ny := 2\n",
                "x := f(a2, b)\n",
            ),
            (
                "both sides spread",
                Language::JavaScript,
                "f(a, b, c);\n",
                "f(a,\n  b, c);\n",
                "f(a, b,\n  c2);\n",
            ),
        ];
        for (name, lang, b, o, t) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t), None, "{name}");
            assert_eq!(run(*lang, b, t, o), None, "{name} (swapped)");
        }
    }

    /// Comment changes other than a whitespace-separated line-comment
    /// extension stay conflicts.
    #[test]
    fn refuses_comment_changes_that_are_not_extensions() {
        let cases: &[(&str, Language, &str, &str, &str)] = &[
            (
                "spaces",
                Language::Go,
                "x := 1 // a // b\n",
                "x := 1  // a\n",
                "x := 1  // a // c\n",
            ),
            (
                "tabs",
                Language::Go,
                "x := 1 // a // b\n",
                "x := 1\t// a\n",
                "x := 1\t// a // c\n",
            ),
            (
                "opener spacing",
                Language::Go,
                "x := 1 //a // b\n",
                "x := 1 // a\n",
                "x := 1 // a // c\n",
            ),
            (
                "different spaces",
                Language::Go,
                "f()\n",
                "f() // a\n",
                "f()  // a // b\n",
            ),
            (
                "go: deletion versus extension",
                Language::Go,
                "defer f.Close() //nolint:errcheck\n",
                "defer f.Close()\n",
                "defer f.Close() //nolint:errcheck // why\n",
            ),
            (
                "js: different extensions",
                Language::JavaScript,
                "f(a);\n",
                "f(a); //nolint:x // why A\n",
                "f(a); //nolint:x // why B\n",
            ),
            (
                "js: two edits in one comment",
                Language::JavaScript,
                "f(a); // one two\n",
                "f(a); // uno two\n",
                "f(a); // one dos\n",
            ),
            (
                "js: a block comment is not a line comment",
                Language::JavaScript,
                "f(a);\n",
                "f(a); /* a */\n",
                "f(a); /* a */ // b\n",
            ),
            (
                "go: an identifier suffix is not an extension",
                Language::Go,
                "defer f.Close()\n",
                "defer f.Close() //nolint:x\n",
                "defer f.Close() //nolint:xy\n",
            ),
            (
                "go: another lint name is not an extension",
                Language::Go,
                "defer f.Close()\n",
                "defer f.Close() //nolint:x\n",
                "defer f.Close() //nolint:x,y\n",
            ),
            (
                "go: different code tokens",
                Language::Go,
                "f(a); // old\n",
                "f(b); // old\n",
                "f(c); // old // why\n",
            ),
            (
                "go: one side shortens base's comment, other extends the long one",
                Language::Go,
                "defer f.Close() //nolint:errcheck // old reason\n",
                "defer f.Close() //nolint:errcheck\n",
                "defer f.Close() //nolint:errcheck // old reason // more\n",
            ),
            (
                "go: one side deletes `// b`, other rewrites it",
                Language::Go,
                "x := 1 // a // b\n",
                "x := 1 // a\n",
                "x := 1 // a // c\n",
            ),
        ];
        for (name, lang, b, o, t) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(run(*lang, b, o, t), None, "{name}");
            assert_eq!(run(*lang, b, t, o), None, "{name} (swapped)");
        }
    }

    #[test]
    fn requires_final_line_comment_tokens() {
        for (x, y) in [
            ("/* a */", "/* a */ // why"),
            ("f(b);", "f(b); // why"),
            ("//nolint:x", "//nolint:x\n// why"),
        ] {
            let lang = Language::Go;
            let x = tokens(x, lang).unwrap();
            let y = tokens(y, lang).unwrap();
            assert_eq!(comment_extension(&[], &x, &y, lang), None);
            assert_eq!(comment_extension(&[], &y, &x, lang), None);
        }
    }

    #[test]
    fn refuses_comment_extension_inside_multiline_text() {
        for (lang, start, op, end) in [
            (Language::Go, "return `", "//", "`"),
            (Language::JavaScript, "const x = `", "//", "`;"),
            (Language::JavaScript, "/*", "//", "*/"),
            (Language::JavaScript, "const x = `${`", "//", "`}`;"),
            (Language::Python, "\"\"\"", "#", "\"\"\""),
            (Language::Python, "r\"\"\"", "#", "\"\"\""),
            (Language::JavaScript, "const re = /abc/;", "//", ""),
            (Language::Python, "x = r'abc'", "#", ""),
        ] {
            let make = |tail: &str| format!("{start}\nvalue {op} {tail}\n{end}\n");
            let (b, o, t) = (make("old"), make("a"), make(&format!("a {op} b")));
            assert_eq!(run(lang, &b, &o, &t), None, "{start}");
            assert_eq!(run(lang, &b, &t, &o), None, "{start}");
        }
    }

    /// Overlapping, touching or ambiguous edits stay conflicts.
    #[test]
    fn refuses_overlapping_or_ambiguous_edits() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "same token, different edits",
                "f(a);\n",
                "f(b);\n",
                "f(c);\n",
            ),
            (
                "two edits in one string",
                "f('hello world');\n",
                "f('hullo world');\n",
                "f('hello wurld');\n",
            ),
            ("adjacent tokens", "x = a.b;\n", "x = c.b;\n", "x = a.d;\n"),
            (
                "only whitespace between",
                "f(a b);\n",
                "f(x b);\n",
                "f(a y);\n",
            ),
            (
                "both edit one item, one side further",
                "f(a);\n",
                "f(b, c);\n",
                "f(b);\n",
            ),
            (
                "one expression",
                "x = a + b;\n",
                "x = c + b;\n",
                "x = a + d;\n",
            ),
            (
                "both insert at one place",
                "f(a);\n",
                "f(a, b);\n",
                "f(a, c);\n",
            ),
            (
                "rename vs new use of the old name",
                "g(a, b);\n",
                "g(z, b);\n",
                "g(a, a);\n",
            ),
            (
                "new use of a name the other side removed",
                "h(p, q);\n",
                "h(p, p);\n",
                "h(r, q);\n",
            ),
            (
                "one side deletes the statement",
                "f();\ng(a, b);\nh();\n",
                "f();\nh();\n",
                "f();\ng(a, c);\nh();\n",
            ),
            (
                "two edits in one comment",
                "f(a); // one two\n",
                "f(a); // uno two\n",
                "f(a); // one dos\n",
            ),
            (
                "unterminated template literal",
                "x = `a\n${b}`;\n",
                "x = `a2\n${b}`;\n",
                "x = `a\n${c}`;\n",
            ),
        ];
        for (name, b, o, t) in cases {
            let line = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(!line.is_clean(), "{name}: the line merge must conflict");
            assert_eq!(js(b, o, t), None, "{name}");
        }
    }

    #[test]
    fn refuses_long_conflicts_rust_and_marker_lines() {
        // Ours edits the even lines, theirs the odd ones: one conflict of
        // ten lines, more than one statement.
        let b: String = (0..10).map(|i| format!("  a{i},\n")).collect();
        let edit = |parity: usize, to: &str| -> String {
            b.lines()
                .enumerate()
                .map(|(i, l)| {
                    let l = if i % 2 == parity {
                        l.replace('a', to)
                    } else {
                        l.to_owned()
                    };
                    l + "\n"
                })
                .collect()
        };
        let (o, t) = (edit(0, "x"), edit(1, "y"));
        let wrap = |s: &str| format!("f(\n{s});\n");
        assert_eq!(js(&wrap(&b), &wrap(&o), &wrap(&t)), None, "too many lines");
        for name in ["rust", "java"] {
            if let Some(lang) = Language::from_name(name) {
                assert_eq!(
                    run(lang, "f(a, b);\n", "f(x, b);\n", "f(a, y);\n"),
                    None,
                    "{name}"
                );
            }
        }
        let m = "<".repeat(MARKER);
        assert_eq!(
            js(
                &format!("{m}\nf(a, b);\n"),
                &format!("{m}\nf(x, b);\n"),
                &format!("{m}\nf(a, y);\n")
            ),
            None,
            "a line starting with the internal marker"
        );
        assert_eq!(
            js("f(a, b);", "f(x, b);\n", "f(a, y);"),
            None,
            "mixed final newline"
        );
    }

    /// Every conflict of the unit must merge, or none does.
    #[test]
    fn all_conflicts_or_none() {
        let b = "f(a, b);\nk();\nk();\nk();\ng(c, e);\n";
        let o = "f(x, b);\nk();\nk();\nk();\ng(d, e);\n";
        let t = "f(a, y);\nk();\nk();\nk();\ng(e2, e);\n";
        assert_eq!(js(b, o, t), None);
        let o = "f(x, b);\nk();\nk();\nk();\ng(c2, e);\n";
        let t = "f(a, y);\nk();\nk();\nk();\ng(c, e, 1);\n";
        assert_eq!(
            js(b, o, t).as_deref(),
            Some("f(x, y);\nk();\nk();\nk();\ng(c2, e, 1);\n")
        );
    }

    #[test]
    fn tokenizer_keeps_strings_and_comments_whole() {
        let toks = tokens("a = 'x y' // c d\n", Language::JavaScript).unwrap();
        let texts: Vec<&str> = toks.iter().map(|t| t.0).collect();
        assert_eq!(texts, ["a", " ", "=", " ", "'x y'", " ", "// c d", "\n"]);
        assert!(tokens("f('abc\n", Language::JavaScript).is_none());
        assert!(tokens("x = \"\"\"doc", Language::Python).is_none());
        assert!(tokens("/* open", Language::Go).is_none());
        let py = tokens("x = 1  # note\n", Language::Python).unwrap();
        assert!(py.iter().any(|t| t.0 == "# note"));
    }
}
