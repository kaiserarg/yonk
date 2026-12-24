//! Indentation-aware merge of one unit that both sides changed, where one
//! side re-indented it: wrapped a function in a block (`if not
//! TYPE_CHECKING:`, `if (DEBUG) {`) or unwrapped it, and the other side
//! edited its body. A plain line merge sees every line of the re-indented
//! side changed and conflicts on the whole function.
//!
//! Here each version is taken apart into its *wrapper* (the block opener
//! folded in front of the definition), its *pad* (the extra indentation) and
//! its *core* (the definition at the shallowest indentation of the three).
//! The cores are line-merged; the wrapper and pad are merged as one value
//! (one side changed them, or both the same way). The result is the wrapper
//! plus the merged core re-indented by the pad.
//!
//! Re-indenting moves code into or out of a block, so it is only done when
//! the merged core is one self-contained definition: nothing before its
//! header but comments and decorators, and nothing after it at the header's
//! indentation (or, for brace languages, after its closing brace) but a
//! final closer. A statement the other side added next to the definition
//! would otherwise silently change scope (run only under the `if`, or no
//! longer under it). Anything else returns `None`, and the caller keeps the
//! plain line merge's conflict.
//!
//! In Python that line merge can be clean and wrong: a statement added after
//! the definition, in the block the other side removed, keeps its indentation
//! and becomes the end of the definition's body. [`strands_statement`] finds
//! that shape, and the caller conflicts and refuses git's clean result.
//!
//! Inside a multi-line string indentation is content, not layout, so those
//! lines are merged as they are and never re-indented. Only when the
//! re-indenting side itself moved every string along with the block, as
//! formatters do with docstrings, are they treated as code (see [`follow`]).
//!
//! A side can also re-indent a class without moving it: from four spaces to
//! two, say. Then a method's header and body move by different amounts, and
//! no single pad fits. [`relaid`] handles that for brace languages: if base
//! rewritten in the new step is that side's text byte for byte, the side
//! changed nothing else, and the result is the other side's text rewritten
//! the same way. Strings and templates that span lines stay out of it, found
//! in the syntax tree ([`literals_on_one_line`]), and so does every language
//! without an entry there, Python among them.

use std::ops::Range;

use super::{defines, line, line_merge, mentions, split_blank_prefix};
use crate::parse::{named_children, parse_with_tree};
use crate::Language;

/// A version of the unit taken apart: `wrapper` + `core` indented by `pad`,
/// with `export` in front of the core's header line.
struct Shape<'a> {
    wrapper: &'a str,
    pad: &'a str,
    /// The header's `export ` or `export default ` (TS/JS), or "": a
    /// function moved into a block must lose it, so it is merged with the
    /// wrapper, not as part of the core.
    export: &'a str,
    core: String,
}

/// Merge `texts` (base, ours, theirs) of one unit whose definition is named
/// `names` (each side's short name) when one side re-indented it. `Some`
/// only for a clean, self-contained result, with the side (1 ours, 2
/// theirs) whose wrapper and indentation it took, so the caller knows which
/// block it is in; `None` when no side re-indented, the cores conflict, or
/// the result is not safe to re-indent.
pub(super) fn merge(
    texts: [&str; 3],
    names: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
) -> Option<(String, usize)> {
    let split = texts.map(split_blank_prefix);
    let prefix = split[pick(split.map(|s| s.0))?].0;
    let bodies = split.map(|s| s.1);
    let mut lines: [Vec<&str>; 3] = Default::default();
    let mut indents = [""; 3];
    let mut headers = [0usize; 3];
    for i in 0..3 {
        lines[i] = bodies[i].split_inclusive('\n').collect();
        headers[i] = header(&lines[i], names[i])?;
        indents[i] = indent_of(lines[i][headers[i]]);
    }
    if indents[0] == indents[1] && indents[1] == indents[2] {
        return None;
    }
    let shallow = *indents.iter().min_by_key(|s| s.len())?;
    let mut pads = [""; 3];
    for i in 0..3 {
        pads[i] = indents[i].strip_prefix(shallow)?;
    }
    if let Some((text, side)) = relaid(bodies, &lines, headers, indents, names, lang) {
        return Some((format!("{prefix}{text}"), side));
    }
    let python = python(lines[0][headers[0]]);
    let [Some(b), Some(o), Some(t)] = bodies.map(|b| multiline_strings(b, python)) else {
        return None;
    };
    let strings = [b, o, t];
    let follow = follow(bodies, &strings, indents);
    let mut shapes: Vec<Shape> = Vec::with_capacity(3);
    for i in 0..3 {
        let raw = if follow {
            vec![false; lines[i].len()]
        } else {
            inside(&lines[i], &strings[i])
        };
        shapes.push(shape(bodies[i], &lines[i], &raw, headers[i], pads[i])?);
    }
    let side = pick([0, 1, 2].map(|i| (shapes[i].wrapper, shapes[i].pad, shapes[i].export)))?;
    let (wrapper, pad, export) = (shapes[side].wrapper, shapes[side].pad, shapes[side].export);
    let m = line_merge(&shapes[0].core, &shapes[1].core, &shapes[2].core, opts);
    if !m.is_clean() {
        return None;
    }
    let core: Vec<&str> = m.text.split_inclusive('\n').collect();
    let merged = multiline_strings(&m.text, python)?;
    let raw = if follow {
        vec![false; core.len()]
    } else {
        // Lines of both sides in one string: which indentation is right?
        let of = |i: usize, s: &str| {
            strings[i]
                .iter()
                .any(|r| bodies[i].get(r.clone()) == Some(s))
        };
        if !merged
            .iter()
            .all(|r| m.text.get(r.clone()).is_some_and(|s| of(1, s) || of(2, s)))
        {
            return None;
        }
        inside(&core, &merged)
    };
    if !self_contained(&core, &raw, shallow, &names) {
        return None;
    }
    let head = first_code(&core)?;
    let mut out = String::with_capacity(prefix.len() + wrapper.len() + m.text.len() * 5 / 4);
    out.push_str(prefix);
    out.push_str(wrapper);
    for (i, l) in core.iter().enumerate() {
        if !raw[i] && !blank(l) {
            out.push_str(pad);
        }
        if i == head {
            out.push_str(export);
        }
        out.push_str(l);
    }
    Some((out, side))
}

/// Whether every string and template literal of `text`, a method in `lang`,
/// is on one line, so that no line's indentation is a literal's content. Read
/// from the syntax tree: telling a string from a regex, a lifetime or a raw
/// string takes the language's own lexer. False when `text` doesn't parse as
/// a member, or `lang` has no entry here.
fn literals_on_one_line(lang: Language, text: &str) -> bool {
    let before = match lang.name() {
        "typescript" | "tsx" | "javascript" | "java" => "class Y {\n",
        "rust" => "impl Y {\n",
        _ => return false,
    };
    let Ok(parsed) = parse_with_tree(lang, &[before, text, "\n}\n"].concat()) else {
        return false;
    };
    let mut work = vec![parsed.tree.root_node()];
    while let Some(node) = work.pop() {
        // Only what spans lines can hold a literal that does.
        if node.start_position().row == node.end_position().row {
            continue;
        }
        // `string`, `string_literal`, `raw_string_literal`, `template_string`
        // and `template_literal_type`, in the grammars above.
        if node.kind().contains("string") || node.kind().contains("template") {
            return false;
        }
        work.extend(named_children(node));
    }
    true
}

/// The merge of a brace-language method that one side only re-indented,
/// from one indentation step to another at the same nesting depth: the other
/// side's text in the new step, and the side (1 ours, 2 theirs) whose name
/// it has. The arguments are the versions' texts, those texts' lines, their
/// header lines with the indentation of each, the method's names and its
/// language. `None` unless base in the new step is the re-indented side byte
/// for byte, and when a string or template spans lines.
fn relaid(
    bodies: [&str; 3],
    lines: &[Vec<&str>; 3],
    headers: [usize; 3],
    indents: [&str; 3],
    names: [&str; 3],
    lang: Language,
) -> Option<(String, usize)> {
    let (moved, other) = match [1, 2].map(|i| indents[i] == indents[0]) {
        [false, true] => (1, 2),
        [true, false] => (2, 1),
        _ => return None,
    };
    // The body's first line is one step deeper than the header.
    let step = |i: usize| {
        let first = lines[i].iter().skip(headers[i] + 1).find(|l| !blank(l))?;
        let step = indent_of(first).strip_prefix(indents[i])?;
        (step.len() >= 2 && spaces(step)).then_some(step.len())
    };
    let (from, to) = (step(0)?, step(moved)?);
    let depth = levels(indents[0], from)?;
    // At another depth, the side moved the method into or out of a block.
    if from == to || depth == 0 || levels(indents[moved], to) != Some(depth) {
        return None;
    }
    if relay(&lines[0], from, to)? != bodies[moved] {
        return None;
    }
    let out = relay(&lines[other], from, to)?;
    let whole = |text: &str, header: usize| {
        let lines: Vec<&str> = text.split_inclusive('\n').collect();
        method(&lines, header)
            && self_contained(&lines, &vec![false; lines.len()], indents[moved], &names)
    };
    if !whole(bodies[moved], headers[moved]) || !whole(&out, headers[other]) {
        return None;
    }
    // Last, as it parses. The re-indented side is base but for its layout.
    if ![0, other]
        .iter()
        .all(|&i| literals_on_one_line(lang, bodies[i]))
    {
        return None;
    }
    // The text is the other side's, so its name is the merged one.
    Some((out, pick(names)?))
}

/// `lines` with each line's indentation, a whole number of `from` spaces,
/// made as many times `to` spaces. A line starting with `*` may have one
/// space more, as in a JSDoc comment. `None` for any other indentation.
fn relay(lines: &[&str], from: usize, to: usize) -> Option<String> {
    let mut out = String::with_capacity(lines.iter().map(|l| l.len()).sum::<usize>() * 5 / 4);
    for l in lines {
        if blank(l) {
            out.push_str(l);
            continue;
        }
        let indent = indent_of(l);
        let code = l.strip_prefix(indent)?;
        let (levels, extra) = match (levels(indent, from), indent.strip_suffix(' ')) {
            (Some(n), _) => (n, ""),
            (None, Some(less)) if code.starts_with('*') => (levels(less, from)?, " "),
            _ => return None,
        };
        out.extend(std::iter::repeat(' ').take(levels * to));
        out.push_str(extra);
        out.push_str(code);
    }
    Some(out)
}

/// How many times `step` spaces `indent` is, if it is that exactly.
fn levels(indent: &str, step: usize) -> Option<usize> {
    (step > 0 && spaces(indent) && indent.len() % step == 0).then(|| indent.len() / step)
}

fn spaces(s: &str) -> bool {
    s.bytes().all(|b| b == b' ')
}

/// Whether the definition with header line `header` looks like a method with
/// a braced body: not a property or a Python class-level dict (`X = {`).
fn method(lines: &[&str], header: usize) -> bool {
    let closed = lines.iter().rev().find(|l| !blank(l));
    let name = lines
        .get(header)
        .and_then(|l| l.split(['(', '{', '<']).next());
    closed.is_some_and(|l| l.trim() == "}") && name.is_some_and(|n| !n.contains(['=', ':']))
}

/// Whether one side moved the Python definition named `names` out of its
/// block (or to a shallower one) while the other, which left it where it was,
/// added code after it in that block. `texts` are base, ours and theirs. A
/// line merge would leave the added code at its old indentation, as dead code
/// at the end of the definition. Whether it belongs at the new indentation or
/// still under the block's opener can't be told from this unit alone.
pub(super) fn strands_statement(texts: [&str; 3], names: [&str; 3]) -> bool {
    if texts[1] == texts[0] || texts[2] == texts[0] {
        return false;
    }
    let lines = texts.map(|t| t.split_inclusive('\n').collect::<Vec<_>>());
    let mut headers = [0usize; 3];
    let mut indents = [""; 3];
    for i in 0..3 {
        let Some(h) = header(&lines[i], names[i]) else {
            return false;
        };
        headers[i] = h;
        indents[i] = indent_of(lines[i][h]);
    }
    let other = match [1, 2].map(|i| indents[i] == indents[0]) {
        [false, true] => 2,
        [true, false] => 1,
        _ => return false,
    };
    let moved = indents[3 - other];
    if moved.len() >= indents[0].len() || !indents[0].starts_with(moved) {
        return false;
    }
    let tail = |i: usize| block_tail(texts[i], &lines[i], headers[i], indents[i]);
    let (Some(mut was), Some(is)) = (tail(0), tail(other)) else {
        return false;
    };
    // A line base's tail doesn't have, or not as often.
    is.iter().any(|l| match was.iter().position(|w| w == l) {
        Some(at) => {
            was.swap_remove(at);
            false
        }
        None => true,
    })
}

/// The code lines after the Python definition with header line `header` but
/// still in its block: from the first one at the header's indentation `at` to
/// the first one outside the block. Blank lines, comments, the insides of
/// multi-line strings and lines that close a bracket (the end of a multi-line
/// signature) don't count. `None` when a string never closes.
fn block_tail<'a>(text: &str, lines: &[&'a str], header: usize, at: &str) -> Option<Vec<&'a str>> {
    let raw = inside(lines, &multiline_strings(text, true)?);
    let mut tail = Vec::new();
    for (l, raw) in lines.iter().zip(raw).skip(header + 1) {
        let code = l.trim();
        if raw || code.is_empty() || code.starts_with(['#', ')', ']', '}']) {
            continue;
        }
        if !l.starts_with(at) {
            break;
        }
        if !tail.is_empty() || indent_of(l) == at {
            tail.push(l.trim_end());
        }
    }
    Some(tail)
}

/// The 3-way merge of a value: the side (1 ours, 2 theirs) whose value wins
/// because only it changed the value or both changed it the same way.
fn pick<T: PartialEq>([b, o, t]: [T; 3]) -> Option<usize> {
    if o == t || t == b {
        Some(1)
    } else if o == b {
        Some(2)
    } else {
        None
    }
}

/// A line's leading whitespace.
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// A comment or decorator line: may sit in front of a definition's header.
fn annotation(line: &str) -> bool {
    let l = line.trim_start();
    ["#", "//", "/*", "*", "@"].iter().any(|p| l.starts_with(p))
}

/// The first line of `lines` holding code: not blank, a decorator or
/// (part of) a comment. Unlike [`annotation`], a line that only starts like
/// a comment (`/* init */ setup();`, Python's `*rest, last = items()`) is
/// code.
fn first_code(lines: &[&str]) -> Option<usize> {
    let mut in_comment = false;
    lines.iter().position(|l| {
        let mut l = l.trim();
        loop {
            if in_comment {
                let Some((_, rest)) = l.split_once("*/") else {
                    return false;
                };
                in_comment = false;
                l = rest.trim_start();
            }
            match l.strip_prefix("/*") {
                Some(rest) => {
                    in_comment = true;
                    l = rest;
                }
                None => return !l.is_empty() && !["#", "//", "@"].iter().any(|p| l.starts_with(p)),
            }
        }
    })
}

/// The line holding the definition's header: the first defining `name`,
/// else the first code line mentioning it (`class C:`).
fn header(lines: &[&str], name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    lines.iter().position(|l| defines(l, name)).or_else(|| {
        lines
            .iter()
            .position(|l| !annotation(l) && mentions(l, name))
    })
}

/// Take `body` apart: the lines before the run of `pad`-indented (or blank)
/// lines that holds the header are the wrapper; the rest, every line of it
/// `pad`-indented or blank, loses `pad` and is the core. Lines inside a
/// multi-line string (`raw`) are kept as they are. `None` if a line
/// after the header is not indented by `pad` (the side put code outside the
/// block in this unit).
fn shape<'a>(
    body: &'a str,
    lines: &[&'a str],
    raw: &[bool],
    header: usize,
    pad: &'a str,
) -> Option<Shape<'a>> {
    let mut start = header;
    while start > 0 && (blank(lines[start - 1]) || lines[start - 1].starts_with(pad)) {
        start -= 1;
    }
    while start < header && blank(lines[start]) {
        start += 1;
    }
    if pad.is_empty() {
        start = 0;
    }
    let wrapper_len: usize = lines[..start].iter().map(|l| l.len()).sum();
    let mut core = String::with_capacity(body.len());
    let mut export = "";
    for (i, l) in lines.iter().enumerate().skip(start) {
        if blank(l) || raw[i] {
            core.push_str(l);
            continue;
        }
        let mut l = l.strip_prefix(pad)?;
        if i == header {
            export = EXPORTS
                .iter()
                .find(|e| l.starts_with(*e))
                .map_or("", |e| &l[..e.len()]);
            l = &l[export.len()..];
        }
        core.push_str(l);
    }
    Some(Shape {
        wrapper: &body[..wrapper_len],
        pad,
        export,
        core,
    })
}

/// The `export` prefixes a TS/JS definition's header may have, longest
/// first.
const EXPORTS: [&str; 2] = ["export default ", "export "];

/// Whether a definition with header line `head` is Python's: how to read
/// comments and backticks.
fn python(head: &str) -> bool {
    let code = head.split('#').next().unwrap_or("").trim();
    code.ends_with(':') || code.starts_with("def ") || code.starts_with("async def ")
}

/// Whether the side that re-indented the definition also moved the lines of
/// all of base's multi-line strings by as much, and the other side edited
/// at most one string and added or removed none. Then a string's lines may
/// be merged and re-indented like code. A changed string that is not in
/// base's place (see [`same_place`]) may be a new one, not an edit. `strings`
/// are the versions' strings in `bodies`, `indents` the versions'
/// indentation.
fn follow(bodies: [&str; 3], strings: &[Vec<Range<usize>>; 3], indents: [&str; 3]) -> bool {
    let n = strings[0].len();
    if n == 0 || strings.iter().any(|s| s.len() != n) {
        return false;
    }
    let text = |v: usize, i: usize| bodies[v].get(strings[v][i].clone()).unwrap_or("");
    [(1, 2), (2, 1)].into_iter().any(|(moved, other)| {
        indents[moved] != indents[0]
            && indents[other] == indents[0]
            && (0..n)
                .all(|i| same_but_indent(text(0, i), text(moved, i), [indents[0], indents[moved]]))
            && {
                let mut changed = (0..n).filter(|&i| text(other, i) != text(0, i));
                changed.next().map_or(true, |i| {
                    changed.next().is_none()
                        && same_place(
                            [bodies[0], bodies[other]],
                            [&strings[0][i], &strings[other][i]],
                        )
                })
            }
    })
}

/// Whether the string at `at[1]` in `texts[1]` is where the one at `at[0]`
/// in `texts[0]` is: after the same code on its line, and with all the text
/// before it or all the text after it the same. A string that replaced one
/// elsewhere, or in another statement, is not.
fn same_place(texts: [&str; 2], at: [&Range<usize>; 2]) -> bool {
    let before = [0, 1].map(|i| texts[i].get(..at[i].start).unwrap_or(""));
    let after = [0, 1].map(|i| texts[i].get(at[i].end..).unwrap_or(""));
    let on_line = before.map(|b| b.rsplit('\n').next());
    on_line[0] == on_line[1] && (before[0] == before[1] || after[0] == after[1])
}

/// For each of `lines`, whether it starts inside one of `strings` (ranges
/// in the text the lines make up).
fn inside(lines: &[&str], strings: &[Range<usize>]) -> Vec<bool> {
    let mut at = 0;
    let mut left = strings.iter().peekable();
    lines
        .iter()
        .map(|l| {
            while left.next_if(|r| r.end <= at).is_some() {}
            let inside = left.peek().is_some_and(|r| r.start < at);
            at += l.len();
            inside
        })
        .collect()
}

/// Whether the string `b` is `a` with the indentation `from` of every
/// non-blank line after the first replaced by `to`.
fn same_but_indent(a: &str, b: &str, [from, to]: [&str; 2]) -> bool {
    let (mut a, mut b) = (a.split('\n'), b.split('\n'));
    if a.next() != b.next() {
        return false;
    }
    loop {
        match (a.next(), b.next()) {
            (None, None) => return true,
            (Some(x), Some(y)) if blank(x) && blank(y) => {}
            (Some(x), Some(y)) => match (x.strip_prefix(from), y.strip_prefix(to)) {
                (Some(x), Some(y)) if x == y => {}
                _ => return false,
            },
            _ => return false,
        }
    }
}

/// Where the string literals in `text` that span lines are, in order,
/// delimiters included: triple-quoted strings, strings continued by a
/// backslash and, unless `python`, template literals. `None` when one never
/// closes. An ordinary quote left open at the end of its line (an apostrophe
/// in JSX text, a regex) opened no string.
fn multiline_strings(text: &str, python: bool) -> Option<Vec<Range<usize>>> {
    let b = text.as_bytes();
    let mut found = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let rest = &b[i..];
        let end = match b[i] {
            b'#' if python => i + until(rest, b"\n").unwrap_or(rest.len()),
            b'/' if !python && rest.starts_with(b"//") => {
                i + until(rest, b"\n").unwrap_or(rest.len())
            }
            b'/' if !python && rest.starts_with(b"/*") => i + 4 + until(rest.get(2..)?, b"*/")?,
            b'`' if !python => i + template_len(rest)?,
            b'"' if rest.starts_with(b"\"\"\"") => i + quoted_len(rest, b"\"\"\"")?,
            b'\'' if rest.starts_with(b"\'\'\'") => i + quoted_len(rest, b"\'\'\'")?,
            b'"' | b'\'' => i + quoted_len(rest, &rest[..1]).unwrap_or(1),
            _ => {
                i += 1;
                continue;
            }
        };
        // Both ends are next to an ASCII byte or at the end of `text`.
        let literal = text.get(i..end)?;
        if literal.contains('\n') && !literal.starts_with('/') {
            found.push(i..end);
        }
        i = end;
    }
    Some(found)
}

fn until(b: &[u8], what: &[u8]) -> Option<usize> {
    b.windows(what.len()).position(|w| w == what)
}

/// The length of the string literal `b` starts with, delimited by `quote`;
/// a one-character quote doesn't span lines unless a backslash continues it.
fn quoted_len(b: &[u8], quote: &[u8]) -> Option<usize> {
    let mut i = quote.len();
    while i < b.len() {
        if b[i..].starts_with(quote) {
            return Some(i + quote.len());
        }
        match b[i] {
            b'\\' if b[i + 1..].starts_with(b"\r\n") => i += 3,
            b'\\' => i += 2,
            b'\n' if quote.len() == 1 => return None,
            _ => i += 1,
        }
    }
    None
}

/// The length of the template literal `b` starts with, the code in its
/// `${}` and the templates nested there included.
fn template_len(b: &[u8]) -> Option<usize> {
    // Per open template, the open braces of its current `${}` (0: in text).
    let mut open = vec![0usize];
    let mut i = 1;
    while i < b.len() {
        let braces = open.last_mut()?;
        match b[i] {
            b'\\' => i += 1,
            b'`' if *braces == 0 => {
                open.pop();
                if open.is_empty() {
                    return Some(i + 1);
                }
            }
            b'`' => open.push(0),
            b'$' if *braces == 0 && b.get(i + 1) == Some(&b'{') => {
                *braces = 1;
                i += 1;
            }
            b'{' if *braces > 0 => *braces += 1,
            b'}' if *braces > 0 => *braces -= 1,
            b'"' | b'\'' if *braces > 0 => {
                i += quoted_len(&b[i..], &b[i..=i]).unwrap_or(1);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    None
}

/// A line of only closing brackets and punctuation (`}`, `});`).
fn closer(line: &str) -> bool {
    let l = line.trim();
    !l.is_empty() && l.bytes().all(|b| b"})];,".contains(&b))
}

/// Whether `text` is one definition at indentation `at`, safe to move into
/// or out of a block as a whole: comments and decorators, then the header
/// (defining one of `names`) at `at`, then only lines indented deeper than
/// `at`, except a last line of closers at `at`. A header not ending in `:`
/// (a brace language) must also stay open, by bracket count, until that last
/// line, so a one-line `function f() {}` followed by indented code is not
/// taken for one definition. Lines inside a multi-line string (`raw`) may
/// have any indentation.
fn self_contained(lines: &[&str], raw: &[bool], at: &str, names: &[&str; 3]) -> bool {
    let Some(h) = first_code(lines) else {
        return false;
    };
    let head = lines[h];
    if indent_of(head) != at || !names.iter().any(|n| header(&[head], n).is_some()) {
        return false;
    }
    if lines[..h].iter().any(|l| !blank(l) && !l.starts_with(at)) {
        return false;
    }
    let Some(last) = lines.iter().rposition(|l| !blank(l)) else {
        return false;
    };
    let deeper = |l: &str| {
        l.strip_prefix(at)
            .is_some_and(|r| r.starts_with([' ', '\t']))
    };
    for (i, l) in lines.iter().enumerate().take(last + 1).skip(h + 1) {
        if raw[i] || blank(l) || deeper(l) || (i == last && indent_of(l) == at && closer(l)) {
            continue;
        }
        return false;
    }
    if head.trim_end().ends_with(':') {
        return true;
    }
    // Brace language: the definition closes on its last line, not before.
    let mut scan = Brackets::default();
    for (i, l) in lines.iter().enumerate().take(last + 1).skip(h) {
        let Some(depth) = scan.line(l) else {
            return false;
        };
        if (depth == 0) != (i == last) {
            return false;
        }
    }
    true
}

/// A rough bracket counter that skips string literals and `//` comments.
#[derive(Default)]
struct Brackets {
    depth: usize,
    quote: Option<u8>,
}

impl Brackets {
    /// The depth after `line`; `None` if it closes more than it opened.
    fn line(&mut self, line: &str) -> Option<usize> {
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            match self.quote {
                Some(_) if c == b'\\' => i += 1,
                Some(q) if c == q => self.quote = None,
                Some(_) => {}
                None => match c {
                    b'"' | b'\'' | b'`' => self.quote = Some(c),
                    b'/' if b.get(i + 1) == Some(&b'/') => break,
                    b'{' | b'(' | b'[' => self.depth += 1,
                    b'}' | b')' | b']' => self.depth = self.depth.checked_sub(1)?,
                    _ => {}
                },
            }
            i += 1;
        }
        // Only template literals span lines.
        if self.quote != Some(b'`') {
            self.quote = None;
        }
        Some(self.depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(b: &str, o: &str, t: &str, name: &str) -> Option<String> {
        // The language only matters to `relaid`, which no Python text reaches
        // the end of: it doesn't parse as TypeScript.
        let opts = line::MergeOptions::default();
        merge([b, o, t], [name; 3], &opts, Language::TypeScript).map(|r| r.0)
    }

    const PY_BASE: &str = "\n\ndef f(a):\n    x = a + 1\n    y = x * 2\n    return y\n";
    const PY_WRAPPED: &str =
        "\n\nif not TYPE_CHECKING:\n\n    def f(a):\n        x = a + 1\n        y = x * 2\n        return y\n";

    #[test]
    fn wrap_versus_body_edit() {
        let edited = PY_BASE.replace("return y", "return y + 1");
        let want = PY_WRAPPED.replace("return y", "return y + 1");
        assert_eq!(run(PY_BASE, PY_WRAPPED, &edited, "f"), Some(want.clone()));
        assert_eq!(run(PY_BASE, &edited, PY_WRAPPED, "f"), Some(want));
    }

    #[test]
    fn unwrap_versus_body_edit() {
        let edited = PY_WRAPPED.replace("x = a + 1", "x = a + 3");
        let want = PY_BASE.replace("x = a + 1", "x = a + 3");
        assert_eq!(run(PY_WRAPPED, PY_BASE, &edited, "f"), Some(want.clone()));
        assert_eq!(run(PY_WRAPPED, &edited, PY_BASE, "f"), Some(want));
    }

    #[test]
    fn no_reindent_or_a_conflict_is_none() {
        let a = PY_BASE.replace("x = a + 1", "x = a + 2");
        let b = PY_BASE.replace("x = a + 1", "x = a + 3");
        // Same indentation everywhere: not this merge's job.
        assert_eq!(run(PY_BASE, &a, &b, "f"), None);
        // The wrap also edits the line the other side edits.
        let wrapped = PY_WRAPPED.replace("x = a + 1", "x = a + 2");
        assert_eq!(run(PY_BASE, &wrapped, &b, "f"), None);
        // Two different wraps.
        let other = PY_WRAPPED.replace("if not TYPE_CHECKING:", "if DEBUG:");
        assert_eq!(run(PY_BASE, PY_WRAPPED, &other, "f"), None);
    }

    #[test]
    fn code_outside_the_block_is_none() {
        // The wrapping side left a top-level line in the unit.
        let wrapped = format!("{PY_WRAPPED}print(f(1))\n");
        let edited = PY_BASE.replace("return y", "return y + 1");
        assert_eq!(run(PY_BASE, &wrapped, &edited, "f"), None);
    }

    #[test]
    fn statement_added_next_to_the_definition_is_none() {
        // Re-indenting would move theirs' top-level statement into the block.
        let after = format!("{PY_BASE}print(f(1))\n");
        let before = PY_BASE.replace("def f", "setup()\ndef f");
        for t in [after, before] {
            assert_eq!(run(PY_BASE, PY_WRAPPED, &t, "f"), None, "{t}");
        }
    }

    #[test]
    fn strands_statement_cases() {
        let base = "if X:\n    def f():\n        return 1\n";
        let ours = "def f():\n    return 1\n";
        let add = |s: &str| format!("{base}{s}");
        let sig = "if X:\n    def f(\n        a,\n    ):\n        return a\n";
        let sig_out = "def f(\n    a,\n):\n    return a\n";
        let string = "if X:\n    def f():\n        return \"\"\"a\n    b\"\"\"\n";
        let string_out = "def f():\n    return \"\"\"a\n    b\"\"\"\n";
        let tabs = "if X:\n\tdef f():\n\t\treturn 1\n";
        let two = add("    y = 1\n");
        let two_out = format!("{ours}y = 1\n");
        let deep = "if X:\n    if Y:\n        def f():\n            return 1\n";
        let yes = [
            (base, ours, add("\n    y = f()\n")),
            (base, ours, add("    y = f()\n")),
            (base, ours, add("    # why\n    y = f()\n")),
            // The opener is a unit of its own.
            (&base[6..], ours, add("\n    y = f()\n")[6..].to_owned()),
            (sig, sig_out, format!("{sig}\n    y = f(1)\n")),
            (string, string_out, format!("{string}\n    y = f()\n")),
            (tabs, ours, format!("{tabs}\n\ty = f()\n")),
            (&two, &two_out, format!("{two}\n    z = 2\n")),
            // The same statement once more.
            (&two, &two_out, format!("{two}\n    y = 1\n")),
            (deep, base, format!("{deep}\n        y = f()\n")),
        ];
        for (b, o, t) in &yes {
            assert!(strands_statement([b, o, t], ["f"; 3]), "{t}");
            assert!(strands_statement([b, t, o], ["f"; 3]), "swapped {t}");
        }
        let no = [
            (base, ours, base.to_owned()),
            // After the block, a comment, the body.
            (base, ours, add("\ny = f()\n")),
            (base, ours, add("\n    # note\n")),
            (base, ours, base.replace("return 1", "return 2")),
            (base, ours, add("        more()\n")),
            (sig, sig_out, sig.replace("return a", "return a + 1")),
            (&two, &two_out, two.replace("return 1", "return 2")),
            // Wrapped, not unwrapped; not re-indented at all.
            (ours, base, format!("{ours}\ny = f()\n")),
            (base, base, add("\n    y = f()\n")),
            // A string that never closes, no definition, nothing.
            (base, ours, add("\n    y = \"\"\"a\n")),
            (base, ours, "x = 1\n".to_owned()),
            (base, ours, String::new()),
            ("", "", String::new()),
        ];
        for (b, o, t) in &no {
            assert!(!strands_statement([b, o, t], ["f"; 3]), "{t}");
            assert!(!strands_statement([b, t, o], ["f"; 3]), "swapped {t}");
        }
    }

    #[test]
    fn brace_one_liner_followed_by_indented_code_is_none() {
        let base = "function f() { return 1; }\n";
        let wrapped = "if (X) {\n  function f() { return 1; }\n";
        let theirs = "function f() { return 1; }\n  foo();\n";
        assert_eq!(run(base, wrapped, theirs, "f"), None);
    }

    #[test]
    fn typescript_wrap_versus_body_edit() {
        let base = "export function f(a: number): number {\n  const b = a + 1;\n  const c = b * 2;\n  return c;\n}\n";
        let wrapped = "if (DEBUG) {\n  function f(a: number): number {\n    const b = a + 1;\n    const c = b * 2;\n    return c;\n  }\n";
        let edited = base.replace("return c;", "return c + 1;");
        let want = wrapped.replace("return c;", "return c + 1;");
        assert_eq!(run(base, wrapped, &edited, "f"), Some(want.clone()));
        assert_eq!(run(base, &edited, wrapped, "f"), Some(want));
    }

    /// `merge` both ways round, which must agree.
    fn both(b: &str, o: &str, t: &str) -> Option<String> {
        let r = run(b, o, t, "f");
        assert_eq!(run(b, t, o, "f"), r);
        r
    }

    const TS_BASE: &str = "function f(a) {\n  const x = a;\n  return x;\n}\n";
    const TS_WRAPPED: &str =
        "if (DEBUG) {\n  function f(a) {\n    const x = a;\n    return x;\n  }\n";

    #[test]
    fn an_added_multiline_string_is_never_reindented() {
        // Shrunk from tests/property_reindent.rs: the block's indentation
        // went into (or came out of) the new string's contents.
        let py = |s: &str| {
            s.replace(
                "x = a + 1\n",
                "x = a + 1; s = \"\"\"open\n            text\"\"\"\n",
            )
        };
        let ts = |s: &str| {
            s.replace(
                "const x = a;\n",
                "const x = a, s = `open\n          text`;\n",
            )
        };
        for (b, m) in [(PY_BASE, PY_WRAPPED), (PY_WRAPPED, PY_BASE)] {
            assert_eq!(both(b, m, &py(b)), Some(py(m)));
        }
        for (b, m) in [(TS_BASE, TS_WRAPPED), (TS_WRAPPED, TS_BASE)] {
            assert_eq!(both(b, m, &ts(b)), Some(ts(m)));
        }
    }

    #[test]
    fn an_added_string_next_to_a_reindented_one_is_kept() {
        // Shrunk: the added string, moved, equals base's; or base's, moved,
        // equals the added one.
        let s = |pad: &str, name: &str, at: usize| {
            format!(
                "{pad}    {name} = \"\"\"open\n{}text\"\"\"\n",
                " ".repeat(at)
            )
        };
        let put = |f: &str, pad: &str, s: &str| {
            let x = format!("{pad}    x = a");
            f.replace(&x, &format!("{s}{x}"))
        };
        for added in [4, 8, 12] {
            let old = put(PY_BASE, "", &s("", "s0", 4));
            let wrapped = put(PY_WRAPPED, "    ", &s("    ", "s0", 8));
            let new = put(PY_BASE, "", &(s("", "s1", added) + &s("", "s0", 4)));
            let want = s("    ", "s1", added) + &s("    ", "s0", 8);
            assert_eq!(
                both(&old, &wrapped, &new),
                Some(put(PY_WRAPPED, "    ", &want))
            );
            let new = put(PY_WRAPPED, "    ", &want);
            let want = s("", "s1", added) + &s("", "s0", 4);
            assert_eq!(both(&wrapped, &old, &new), Some(put(PY_BASE, "", &want)));
        }
    }

    #[test]
    fn a_string_replaced_by_an_unrelated_one_is_not_reindented() {
        // The moving side took base's string along; the other side dropped it
        // and added a new one, whose contents must stay as written.
        let doc = |pad: &str| format!("{pad}\"\"\"Doc.\n\n{pad}More.\n{pad}\"\"\"\n");
        let base = format!("def f(a):\n{}    x = a\n    return x\n", doc("    "));
        let wrapped = format!(
            "if not DEBUG:\n    def f(a):\n{}        x = a\n        return x\n",
            doc("        ")
        );
        let sql = "sql = \"\"\"\n    select 1\n      from t\n    \"\"\"\n";
        let call = "run(\"\"\"\n    select 1\n    \"\"\")\n";
        for new in [sql, call] {
            // In the docstring's place, and further down.
            for (from, to) in [
                ("    x = a\n", format!("    {new}    x = a\n")),
                ("    return x\n", format!("    {new}    return x\n")),
            ] {
                let edited = base.replace(&doc("    "), "").replace(from, &to);
                assert_eq!(both(&base, &wrapped, &edited), None, "{edited}");
            }
        }

        let ts = |pad: &str, first: &str, last: &str| {
            format!(
                "{pad}function f(a) {{\n{first}{pad}  const x = a;\n{last}{pad}  return x;\n{pad}}}\n"
            )
        };
        let base = ts("", "  const s = `one\n  two`;\n", "");
        let wrapped = format!(
            "if (DEBUG) {{\n{}",
            ts("  ", "    const s = `one\n    two`;\n", "")
        );
        let new = "  const q = `select\n  from t`;\n";
        // Even assigned to the same name, elsewhere it is another string.
        for new in [new.to_owned(), new.replace("q =", "s =")] {
            assert_eq!(both(&base, &wrapped, &ts("", "", &new)), None, "{new}");
        }
        assert_eq!(both(&base, &wrapped, &ts("", new, "")), None);
    }

    #[test]
    fn a_docstring_moved_with_its_block_takes_the_edit() {
        let base = "def f(a):\n    \"\"\"Doc.\n\n    More.\n    \"\"\"\n    return a\n";
        let wrapped = "if X:\n    def f(a):\n        \"\"\"Doc.\n\n        More.\n        \"\"\"\n        return a\n";
        for (from, to) in [("More.", "Less."), ("return a", "return a + 1")] {
            let edit = |s: &str| s.replace(from, to);
            assert_eq!(both(base, wrapped, &edit(base)), Some(edit(wrapped)));
            assert_eq!(both(wrapped, base, &edit(wrapped)), Some(edit(base)));
        }
        // Contents left where they were: an edit next to it keeps them.
        let raw =
            "if X:\n    def f(a):\n        \"\"\"Doc.\n\n    More.\n    \"\"\"\n        return a\n";
        let edit = |s: &str| s.replace("return a", "return a + 1");
        assert_eq!(both(base, raw, &edit(base)), Some(edit(raw)));
    }

    #[test]
    fn code_that_starts_like_a_comment_is_none() {
        // Added before `f` inside the block that the other side removed.
        let py = PY_WRAPPED.replace("    def f", "    *rest, last = items()\n    def f");
        assert_eq!(both(PY_WRAPPED, PY_BASE, &py), None);
        let ts = TS_WRAPPED.replace("  function f", "  /* init */ setup();\n  function f");
        assert_eq!(both(TS_WRAPPED, TS_BASE, &ts), None);
        // A real comment there moves along.
        let doc = |pad: &str, s: &str| {
            s.replace(
                &format!("{pad}function f"),
                &format!("{pad}/**\n{pad} * Doc.\n{pad} */\n{pad}function f"),
            )
        };
        assert_eq!(
            both(TS_WRAPPED, TS_BASE, &doc("  ", TS_WRAPPED)),
            Some(doc("", TS_BASE))
        );
    }

    #[test]
    fn multiline_strings_cases() {
        let two = "x = \"\"\"a\n'b\"\"\" + '''c\nd'''\n";
        let cases: [(&str, bool, Option<&[&str]>); 13] = [
            ("x = 'a' + \"b\"\n", true, Some(&[])),
            (two, true, Some(&["\"\"\"a\n'b\"\"\"", "'''c\nd'''"])),
            ("# it's \"\"\"\nx = 1\n", true, Some(&[])),
            ("x = 'a\\\n  b'\n", true, Some(&["'a\\\n  b'"])),
            ("x = 'a\\\r\n  b'\r\n", true, Some(&["'a\\\r\n  b'"])),
            (
                "x = \"\"\"\\\"\"\"\n\"\"\"\n",
                true,
                Some(&["\"\"\"\\\"\"\"\n\"\"\""]),
            ),
            ("x = \"\"\"a\n", true, None),
            (
                "x = `é\n${g(`b\n${{}}`, '}')}\n`;\n",
                false,
                Some(&["`é\n${g(`b\n${{}}`, '}')}\n`"]),
            ),
            ("x = `a\n", false, None),
            ("// `\n/* ` it's\n */ x = `a`;\n", false, Some(&[])),
            ("<p>don't</p>\n<p>'</p>\n", false, Some(&[])),
            ("/* a", false, None),
            ("x = \"a\\", false, Some(&[])),
        ];
        for (text, python, want) in cases {
            let found = multiline_strings(text, python);
            let found: Option<Vec<&str>> = found.map(|v| v.into_iter().map(|r| &text[r]).collect());
            assert_eq!(found.as_deref(), want, "{text}");
        }
    }

    #[test]
    fn first_code_cases() {
        let cases = [
            ("\n# a\n@b\n// c\ndef f():\n", Some(4)),
            ("/* a\n b\n * c */\nf()\n", Some(3)),
            ("/* a */ f()\n", Some(0)),
            ("/* a\n */ f()\n", Some(1)),
            ("/* a */ /* b */ // c\n", None),
            ("*a, b = c\n", Some(0)),
            ("/* a\n", None),
        ];
        for (text, want) in cases {
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            assert_eq!(first_code(&lines), want, "{text}");
        }
    }

    #[test]
    fn self_contained_cases() {
        let self_contained = |text: &str, at: &str, names: &[&str; 3]| {
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            super::self_contained(&lines, &vec![false; lines.len()], at, names)
        };
        let names = ["f"; 3];
        let yes = [
            ("def f():\n    return 1\n", ""),
            ("# doc\n@dec\ndef f():\n\n    return 1\n", ""),
            ("    def f():\n        return 1\n", "    "),
            ("function f() {\n  return 1;\n}\n", ""),
            ("function f() {\n  const s = \"}\";\n}\n", ""),
            ("def f():\n    x = g(\n)\n", ""),
        ];
        for (text, at) in yes {
            assert!(self_contained(text, at, &names), "{text}");
        }
        let no = [
            ("x = 1\ndef f():\n    return 1\n", ""),
            ("def f():\n    return 1\nx = 1\n", ""),
            ("def f():\n    return 1\n)\nx = 1\n", ""),
            ("def g():\n    return 1\n", ""),
            ("    def f():\n        return 1\n", ""),
            ("function f() {}\n  foo();\n", ""),
            ("function f() {\n}\n  foo();\n}\n", ""),
            ("function f() {\n  return 1;\n", ""),
            ("", ""),
        ];
        for (text, at) in no {
            assert!(!self_contained(text, at, &names), "{text}");
        }
    }

    #[test]
    fn whitespace_only_lines_round_trip() {
        // The wrapping side's whitespace-only line is kept as it wrote it.
        let base = "def f():\n    a = 1\n\n    b = 2\n    return a + b\n";
        let wrapped =
            "if X:\n    def f():\n        a = 1\n    \n        b = 2\n        return a + b\n";
        let edited = base.replace("a + b", "a - b");
        assert_eq!(
            run(base, wrapped, &edited, "f"),
            Some(wrapped.replace("a + b", "a - b"))
        );
    }

    mod files {
        //! Property, through the whole merge: one side wraps `f` in an `if`
        //! block (Python); the other edits a line of `f` and may add a
        //! top-level statement or comment right before or after it. A clean
        //! merge keeps every edit, keeps `f` in the block, and never moves
        //! the top-level statement into it.
        use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
        use proptest::prelude::*;
        use std::path::Path;

        fn file(wrap: bool, edit: Option<usize>, before: &str, after: &str) -> String {
            let pad = if wrap { "    " } else { "" };
            let mut f = String::new();
            for i in 0..4 {
                let v = if edit == Some(i) { 90 + i } else { i };
                f.push_str(&format!("{pad}    v{i} = a + {v}\n"));
            }
            let head = if wrap {
                "if not TYPE_CHECKING:\n\n"
            } else {
                ""
            };
            format!(
                "import os\n\n\n{before}{head}{pad}def f(a):\n{f}{pad}    return v3\n{after}\n\ndef g():\n    return 2\n"
            )
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]
            #[test]
            fn clean_only_when_right(
                edit in proptest::option::of(0usize..4),
                extra in 0usize..5,
                swap in any::<bool>(),
            ) {
                let (before, after) = match extra {
                    1 => ("setup()\n", ""),
                    2 => ("", "\n\nprint(f(1))\n"),
                    3 => ("# about f\n", ""),
                    4 => ("", "print(f(1))\n"),
                    _ => ("", ""),
                };
                let base = file(false, None, "", "");
                let wrapped = file(true, None, "", "");
                let edited = file(false, edit, before, after);
                let (o, t) = if swap { (&wrapped, &edited) } else { (&edited, &wrapped) };
                let r = merge_files_report(Path::new("m.py"), &base, o, t, &MergeOptions::default())
                    .expect("never errors");
                let ctx = format!("({:?})\n--- ours\n{o}--- theirs\n{t}--- merged\n{}", r.strategy, r.outcome.text());
                if let MergeOutcome::Clean(text) = &r.outcome {
                    prop_assert!(text.contains("\n    def f(a):\n"), "f left the block {}", ctx);
                    if let Some(i) = edit {
                        let line = format!("\n        v{i} = a + {}\n", 90 + i);
                        prop_assert!(text.contains(&line), "edit lost {}", ctx);
                    }
                    for stmt in ["setup()", "print(f(1))"] {
                        let nested = format!("    {stmt}");
                        prop_assert!(!text.contains(&nested), "statement nested {}", ctx);
                        if before.contains(stmt) || after.contains(stmt) {
                            prop_assert!(text.contains(&format!("\n{stmt}\n")), "statement lost {}", ctx);
                        }
                    }
                }
                if extra == 0 {
                    prop_assert!(r.outcome.conflicts() == 0, "false conflict {}", ctx);
                }
            }
        }

        mod short_ts {
            //! Property, through the whole merge (bead yonk-47h7): one side wraps
            //! a short exported TS function `f` in `if (DEBUG) {`, dropping
            //! `export`; the other edits a line of `f`, may add a top-level
            //! statement right before or after it, and may change its `export`.
            //! The wrap is matched as a rename however short `f` is. A clean
            //! merge keeps every edit, keeps `f` in the block and unexported,
            //! and never moves the statement into the block; a plain edit next
            //! to the wrap merges clean.
            use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
            use proptest::prelude::*;
            use proptest::test_runner::{Config, RngSeed, TestRunner};
            use std::path::Path;

            fn file(
                wrap: bool,
                lines: usize,
                edit: Option<usize>,
                export: &str,
                extra: (&str, &str),
            ) -> String {
                let pad = if wrap { "  " } else { "" };
                let mut f = String::new();
                for i in 0..lines {
                    let v = if edit == Some(i) { 90 + i } else { i };
                    f.push_str(&format!("{pad}  const v{i} = a + {v};\n"));
                }
                let (open, close) = if wrap {
                    ("if (DEBUG) {\n", "}\n")
                } else {
                    ("", "")
                };
                let export = if wrap { "" } else { export };
                format!(
                "import {{ a }} from \"./a\";\n\n{}{open}{pad}{export}function f(a: number): number {{\n{f}{pad}  return a;\n{pad}}}\n{close}{}\nexport function g(): number {{\n  return 2;\n}}\n",
                extra.0, extra.1
            )
            }

            fn check(
                lines: usize,
                edit: Option<usize>,
                extra: usize,
                export: usize,
                swap: bool,
            ) -> Result<(), TestCaseError> {
                let stmts = match extra {
                    1 => ("setup();\n\n", ""),
                    2 => ("", "\nrun(f(1));\n"),
                    _ => ("", ""),
                };
                let new_export = ["export ", "export default ", ""][export];
                let base = file(false, lines, None, "export ", ("", ""));
                let wrapped = file(true, lines, None, "export ", ("", ""));
                let edited = file(false, lines, edit, new_export, stmts);
                let (o, t) = if swap {
                    (&wrapped, &edited)
                } else {
                    (&edited, &wrapped)
                };
                let r =
                    merge_files_report(Path::new("m.ts"), &base, o, t, &MergeOptions::default())
                        .expect("never errors");
                let ctx = format!(
                    "({:?})\n--- base\n{base}--- ours\n{o}--- theirs\n{t}--- merged\n{}",
                    r.strategy,
                    r.outcome.text()
                );
                if let MergeOutcome::Clean(text) = &r.outcome {
                    prop_assert!(
                        text.contains("if (DEBUG) {\n  function f(a"),
                        "f left the block {}",
                        ctx
                    );
                    prop_assert!(export == 0, "export change merged clean {}", ctx);
                    if let Some(i) = edit {
                        let line = format!("\n    const v{i} = a + {};\n", 90 + i);
                        prop_assert!(text.contains(&line), "edit lost {}", ctx);
                    }
                    for stmt in ["setup();", "run(f(1));"] {
                        prop_assert!(
                            !text.contains(&format!("  {stmt}")),
                            "statement nested {}",
                            ctx
                        );
                        if stmts.0.contains(stmt) || stmts.1.contains(stmt) {
                            prop_assert!(
                                text.contains(&format!("\n{stmt}\n")),
                                "statement lost {}",
                                ctx
                            );
                        }
                    }
                }
                if extra == 0 && export == 0 {
                    prop_assert!(r.outcome.conflicts() == 0, "false conflict {}", ctx);
                }
                Ok(())
            }

            #[test]
            fn short_wrap_clean_only_when_right() {
                let env = Config::default();
                let config = Config {
                    cases: env.cases.max(256),
                    rng_seed: match env.rng_seed {
                        RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                        fixed => fixed,
                    },
                    failure_persistence: None,
                    ..env
                };
                let input = (
                    0usize..4,
                    proptest::option::of(0usize..4),
                    0usize..3,
                    prop_oneof![6 => Just(0usize), 1 => Just(1usize), 1 => Just(2usize)],
                    any::<bool>(),
                );
                let result =
                    TestRunner::new(config).run(&input, |(lines, edit, extra, export, swap)| {
                        check(lines, edit.filter(|&e| e < lines), extra, export, swap)
                    });
                if let Err(e) = result {
                    panic!("{e}");
                }
            }
        }
    }

    /// [`relaid`] on TypeScript texts whose method is `m`.
    fn relay_all(texts: [&str; 3]) -> Option<(String, usize)> {
        let lines = texts.map(|t| t.split_inclusive('\n').collect::<Vec<_>>());
        let headers = [0, 1, 2].map(|i| header(&lines[i], "m").unwrap_or(0));
        let indents = [0, 1, 2].map(|i| lines[i].get(headers[i]).copied().map_or("", indent_of));
        relaid(
            texts,
            &lines,
            headers,
            indents,
            ["m"; 3],
            Language::TypeScript,
        )
    }

    #[test]
    fn relaid_takes_the_edit_in_the_new_step() {
        let base = "    m(a) {\n        return a;\n    }\n";
        let two = "  m(a) {\n    return a;\n  }\n";
        let edit = base.replace("return a", "return b");
        let want = two.replace("return a", "return b");
        assert_eq!(relay_all([base, two, &edit]), Some((want.clone(), 1)));
        assert_eq!(relay_all([base, &edit, two]), Some((want.clone(), 1)));
        assert_eq!(run(base, two, &edit, "m"), Some(want));
    }

    #[test]
    fn relaid_refuses_what_is_not_one_restepped_method() {
        let base = "    m(a) {\n        return a;\n    }\n";
        let two = "  m(a) {\n    return a;\n  }\n";
        let edit = base.replace("return a", "return b");
        let after = format!("{base}    n();\n");
        let cases = [
            ("a statement after the method", [base, two, &after]),
            (
                "wrapped, not re-stepped",
                [two, "    m(a) {\n      return a;\n    }\n", two],
            ),
            (
                "another depth",
                [
                    two,
                    "        m(a) {\n            return a;\n        }\n",
                    two,
                ],
            ),
            ("no side moved", [base, &edit, base]),
            ("both sides moved", [base, two, two]),
            (
                "empty body",
                ["    m() {\n    }\n", "  m() {\n  }\n", "    m() {\n    }\n"],
            ),
            (
                "one line",
                ["    m() {}\n", "  m() {}\n", "    m() { n(); }\n"],
            ),
            (
                "a property",
                [
                    "    m = {\n        a,\n    }\n",
                    "  m = {\n    a,\n  }\n",
                    "    m = {\n        b,\n    }\n",
                ],
            ),
            ("nothing", ["", "", ""]),
        ];
        for (name, [b, o, t]) in cases {
            assert_eq!(relay_all([b, o, t]), None, "{name}");
            assert_eq!(relay_all([b, t, o]), None, "{name}, swapped");
        }
    }

    #[test]
    fn literals_on_one_line_cases() {
        let cases = [
            ("typescript", "x(/`/, `${a}`, 'it\\'s');", true),
            ("typescript", "// it's `\n/* \" ` */", true),
            ("typescript", "x(`a\nb`);", false),
            ("typescript", "x(`${\na}`);", false),
            ("typescript", "x(\"a \\\nb\");", false),
            ("typescript", "let t: `a${\nB}`;", false),
            ("tsx", "return <b title=\"x\">\nit's\n</b>;", true),
            ("tsx", "return <b title=\"x\ny\" />;", false),
            (
                "javascript",
                "const r = /\\/*/; x(`a${`b\nc`}`); /* d */",
                false,
            ),
            ("java", "x(\"a\", '\"');\ny();", true),
            ("java", "x(\"\"\"\n  a\"\"\");", false),
            ("rust", "x::<'static>(r#\"a\"#, '\"');\ny();", true),
            ("rust", "x(r##\"\"a\nb\"\"##);", false),
            ("rust", "x!(\"a\nb\");", false),
            ("rust", "x(b\"a\nb\");", false),
            // Not a method that parses, or no entry for the language.
            ("typescript", "x(;", false),
            ("go", "x()", false),
            ("python", "x()", false),
        ];
        for (lang, body, want) in cases {
            let head = if lang == "rust" { "fn m()" } else { "m()" };
            let text = format!("{head} {{\n{body}\n}}\n");
            let lang = Language::from_name(lang).expect("built in");
            assert_eq!(literals_on_one_line(lang, &text), want, "{lang:?}: {body}");
        }
    }
}
