//! Whether two versions of a Markdown file differ only in layout (bead
//! yonk-cw5k9.24): blank lines, and the padding of tables (spaces around a
//! cell, dashes of a `| --- |` row). `yonk resolve` then keeps the other
//! side's deletion of the file.
//!
//! Both versions are cut into [`Token`]s that leave out exactly those things,
//! and the tokens must be equal. Every other line counts byte for byte:
//! indentation, trailing spaces (a hard line break) and `\r` included. Where
//! a blank can carry meaning it counts too: in front matter, code fences,
//! indented code, `<pre>` and the like, and comments (HTML, and JS in MDX).
//!
//! The scan is no Markdown parser and does not guess. A file with anything in
//! it that could hide where code starts or ends ([`protected`]) counts byte for
//! byte as a whole: a fence behind a list marker or a quote mark, a closing
//! fence at another indentation, a fence in raw HTML or in a comment, a line
//! with an odd number of backticks (a template string or code span over several
//! lines). A wrong "only reformatted" loses somebody's work; a refusal only
//! leaves a conflict.

use std::path::Path;

/// `.md`, `.markdown` or `.mdx`, in any case.
pub(super) fn is_markdown(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| {
            ["md", "markdown", "mdx"]
                .iter()
                .any(|m| e.eq_ignore_ascii_case(m))
        })
}

/// Whether `side` is `base` with only blank lines and table padding changed.
pub(super) fn only_reformatted(base: &str, side: &str) -> bool {
    base == side || matches!((normal(base), normal(side)), (Some(b), Some(s)) if b == s)
}

#[derive(Debug, PartialEq)]
enum Token<'a> {
    /// A line of the front matter at the top. A token of its own: the same
    /// lines below a new blank line are no front matter any more.
    Front(&'a str),
    /// A line that counts as it is.
    Line(&'a str),
    /// A table row: its indentation and its cells without padding.
    Row(&'a str, Vec<String>),
}

/// The tokens of `text`; `None` when it is unclear where blanks count.
fn normal(text: &str) -> Option<Vec<Token<'_>>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let front = front_matter(&lines)?;
    let (head, body) = lines.split_at(front);
    let mut out: Vec<Token> = head.iter().map(|l| Token::Front(l)).collect();
    let protected = protected(body)?;
    // The line at `i`, unless blanks count there.
    let free = |i: usize| match protected.get(i) {
        Some(false) => body.get(i).copied(),
        _ => None,
    };
    let mut i = 0;
    while let Some(&line) = body.get(i) {
        if free(i).is_none() {
            out.push(Token::Line(line));
            i += 1;
        } else if is_blank(line) {
            let end = (i..body.len())
                .find(|&k| !free(k).is_some_and(is_blank))
                .unwrap_or(body.len());
            // These may be blank lines of indented code.
            if body.get(end).is_some_and(|l| is_indented(l)) {
                out.extend(body.iter().take(end).skip(i).map(|l| Token::Line(l)));
            }
            i = end;
        } else if let Some((indent, header, delimiter)) = table_head(line, free(i + 1)) {
            out.push(Token::Row(indent, header));
            out.push(delimiter);
            i += 2;
            while let Some((indent, cells)) = free(i).and_then(row) {
                out.push(Token::Row(indent, cells));
                i += 1;
            }
        } else {
            out.push(Token::Line(line));
            i += 1;
        }
    }
    Some(out)
}

fn is_blank(line: &str) -> bool {
    line.chars().all(|c| matches!(c, ' ' | '\t' | '\r'))
}

/// Indented by 4 columns or more, or by a tab.
fn is_indented(line: &str) -> bool {
    let rest = line.trim_start_matches([' ', '\t']);
    let indent = line.strip_suffix(rest).unwrap_or(line);
    indent.len() >= 4 || indent.contains('\t')
}

/// How many lines the front matter at the top takes. `None` if nothing ends it,
/// or if it holds what would open code or HTML in case it is none.
fn front_matter(lines: &[&str]) -> Option<usize> {
    let mark = lines.first()?.trim_start_matches('\u{feff}').trim_end();
    if mark != "---" && mark != "+++" {
        return Some(0);
    }
    let end = lines.iter().skip(1).position(|l| l.trim_end() == mark)? + 2;
    let plain = |l: &&str| !has_fence(l) && !l.contains('<') && !l.contains("$$");
    lines.iter().take(end).all(plain).then_some(end)
}

/// Text that keeps its blanks: what opens it and what closes it, lower case.
/// Of two that start at the same place the first counts. `/*` is a JS comment,
/// as in MDX (`{/* ... */}`, or in an `export`). It counts in every Markdown
/// file: a glob like `src/*` in prose can then only leave a conflict.
const RAW: [(&str, &str); 10] = [
    ("<pre", "</pre"),
    ("<script", "</script"),
    ("<style", "</style"),
    ("<textarea", "</textarea"),
    ("<!--", "-->"),
    ("/*", "*/"),
    ("<![cdata[", "]]>"),
    ("<!", ">"),
    ("<?", "?>"),
    ("$$", "$$"),
];

/// For each line whether blanks count in it: it opens, closes or is inside a
/// code fence or a [`RAW`] region. `None` when that is unclear, wherever in the
/// file: a marker read wrongly turns every later one around, so neither the
/// lines after it nor those before it can be trusted.
fn protected(lines: &[&str]) -> Option<Vec<bool>> {
    let mut fence: Option<Fence> = None;
    let mut raw = None;
    // An HTML block may run up to the next blank line; a fence in it is text.
    let mut html = false;
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        // To Markdown a lone `\r` ends a line.
        if line.strip_suffix('\r').unwrap_or(line).contains('\r') {
            return None;
        }
        if let Some(open) = fence {
            out.push(true);
            if open.closed_by(line)? {
                fence = None;
                html = false;
            }
        } else if has_fence(line) {
            if html || raw.is_some() {
                return None;
            }
            fence = Some(Fence::opened_by(line)?);
            out.push(true);
        } else {
            if hides_text(line) {
                return None;
            }
            html = !is_blank(line) && (html || line.contains('<'));
            let before = raw.is_some();
            raw = raw_after(raw, line)?;
            out.push(before || raw.is_some());
        }
    }
    (fence.is_none() && raw.is_none()).then_some(out)
}

/// Whether `line` has a code fence's marks anywhere.
fn has_fence(line: &str) -> bool {
    line.contains("```") || line.contains("~~~")
}

/// Whether a template string, a code span or an attribute may go on after
/// `line`, or have started before it.
fn hides_text(line: &str) -> bool {
    // `${` with more than a plain expression up to its `}` may nest a template.
    let nested = line.split("${").skip(1).any(|rest| {
        !rest
            .split_once('}')
            .is_some_and(|(inner, _)| !inner.contains(['`', '{']))
    });
    let attribute = ['"', '\'']
        .iter()
        .any(|&q| line.split(&format!("={q}")).skip(1).any(|v| !v.contains(q)));
    line.matches('`').count() % 2 == 1 || line.contains("\\`") || nested || attribute
}

/// An open code fence.
#[derive(Clone, Copy)]
struct Fence {
    indent: usize,
    mark: char,
    len: usize,
}

impl Fence {
    /// The fence that `line` opens: only spaces may stand before it. Behind a
    /// list marker or a quote mark nobody knows without a parser where it ends.
    fn opened_by(line: &str) -> Option<Fence> {
        let text = line.trim_start_matches(' ');
        let (mark, len, info) = marks(text)?;
        (mark == '~' || !info.contains('`')).then_some(Fence {
            indent: line.len() - text.len(),
            mark,
            len,
        })
    }

    /// Whether `line` closes this fence. `None` when it may or may not: a
    /// closer at another indentation than the opener, or an indented fence
    /// followed by a line further left, which can end the list item it is in.
    fn closed_by(self, line: &str) -> Option<bool> {
        if is_blank(line) {
            return Some(false);
        }
        let indent = line.len() - line.trim_start_matches(' ').len();
        if indent < self.indent {
            return None;
        }
        let closes = marks(line.trim_start()).is_some_and(|(mark, len, rest)| {
            mark == self.mark && len >= self.len && rest.trim().is_empty()
        });
        let text = line.get(indent..).unwrap_or(line);
        let sure = indent == self.indent && marks(text).is_some_and(|(.., rest)| is_blank(rest));
        match (closes, sure) {
            (true, false) => None,
            (closes, _) => Some(closes),
        }
    }
}

/// The fence `text` starts with, as character and length, and what follows it.
fn marks(text: &str) -> Option<(char, usize, &str)> {
    let mark = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = text.trim_start_matches(mark);
    let len = text.len() - rest.len();
    (len >= 3).then_some((mark, len, rest))
}

/// The first [`RAW`] opener in `text` (lower case): what follows it, and its
/// closer.
fn first_raw(text: &str) -> Option<(&str, &'static str)> {
    RAW.iter()
        .filter_map(|(o, c)| text.split_once(o).map(|(pre, post)| (pre.len(), post, *c)))
        .min_by_key(|(at, ..)| *at)
        .map(|(_, post, closer)| (post, closer))
}

/// The closer of the [`RAW`] region still open after `line`, given the one
/// open before it. The outer `None`: a region has another one in it.
fn raw_after(mut open: Option<&'static str>, line: &str) -> Option<Option<&'static str>> {
    let lower = line.to_ascii_lowercase();
    let mut rest = lower.as_str();
    loop {
        if let Some(closer) = open {
            let (inside, after) = match rest.split_once(closer) {
                Some((inside, after)) => (inside, Some(after)),
                None => (rest, None),
            };
            if first_raw(inside).is_some() {
                return None;
            }
            match after {
                Some(after) => rest = after,
                None => return Some(open),
            }
        }
        let Some((after, closer)) = first_raw(rest) else {
            return Some(None);
        };
        rest = after;
        open = Some(closer);
    }
}

/// The header and delimiter row of a table that starts at `line`.
fn table_head<'a>(
    line: &'a str,
    next: Option<&'a str>,
) -> Option<(&'a str, Vec<String>, Token<'a>)> {
    let (indent, header) = row(line)?;
    let (below, cells) = row(next?)?;
    let cells: Option<Vec<String>> = cells.iter().map(|c| delimiter(c)).collect();
    let cells = cells.filter(|c| c.len() == header.len())?;
    Some((indent, header, Token::Row(below, cells)))
}

/// A cell of a delimiter row with one dash: `:---:` is `:-:`.
fn delimiter(cell: &str) -> Option<String> {
    let (left, rest) = cell.strip_prefix(':').map_or(("", cell), |r| (":", r));
    let (right, dashes) = rest.strip_suffix(':').map_or(("", rest), |r| (":", r));
    let ok = !dashes.is_empty() && dashes.chars().all(|c| c == '-');
    ok.then(|| format!("{left}-{right}"))
}

/// The indentation and the unpadded cells of a line that starts and ends with
/// a `|`. A `\|` is text of its cell. Only spaces are padding.
fn row(line: &str) -> Option<(&str, Vec<String>)> {
    let text = line.trim_start_matches(' ');
    let indent = line.strip_suffix(text).filter(|i| i.len() <= 3)?;
    let inner = text.strip_prefix('|')?.strip_suffix('|')?;
    if inner.ends_with('\\') {
        return None;
    }
    let mut cells = Vec::new();
    let mut cell = String::new();
    for part in inner.split('|') {
        cell.push_str(part);
        if part.ends_with('\\') {
            cell.push('|');
        } else {
            cells.push(cell.trim_matches(' ').to_owned());
            cell.clear();
        }
    }
    Some((indent, cells))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[test]
    fn only_markdown_files_count() {
        for yes in ["a.md", "docs/A.MD", "x.markdown", "b/c.mdx"] {
            assert!(is_markdown(yes), "{yes}");
        }
        for no in ["a.py", "a.yaml", "md", ".md", "a.md.txt", "a.rst", "a.md/b"] {
            assert!(!is_markdown(no), "{no}");
        }
    }

    const PAD: (&str, &str) = (
        "| a | b |\n|---|:-:|\n| x | 1 |\n",
        "| a   | b   |\n| --- | :-: |\n| x   | 1   |\n",
    );

    #[test]
    fn layout_alone_is_a_reformat() {
        for (name, base, side) in [
            ("nothing", "a\n", "a\n"),
            ("blank added", "# T\ntext\n", "# T\n\ntext\n"),
            ("blank removed", "a\n\n\n\nb\n", "a\n\nb\n"),
            ("blanks in a blank line", "a\n\nb\n", "a\n \t\nb\n"),
            ("final newline", "a", "a\n"),
            ("table", PAD.0, PAD.1),
            ("empty cell", "| a |\n|-|\n||\n", "| a |\n| - |\n|   |\n"),
            (
                "escaped pipe",
                "|a|\n|-|\n|x \\| y|\n",
                "| a      |\n| ------ |\n| x \\| y |\n",
            ),
            ("one-character lines", "|\n-\n", "|\n\n-\n"),
            (
                "before a fence",
                "a\n```\nx\n\ny\n```\n",
                "a\n\n```\nx\n\ny\n```\n",
            ),
            ("after a fence", "```\nx\n```\nb\n", "```\nx\n```\n\nb\n"),
            (
                "after front matter",
                "---\na: 1\n---\nb\n",
                "---\na: 1\n---\n\nb\n",
            ),
            (
                "after <pre>",
                "<pre>\nx\n</pre>\nb\n",
                "<pre>\nx\n</pre>\n\nb\n",
            ),
            (
                "template on one line",
                "<A b={`c`}>\nd\n",
                "<A b={`c`}>\n\nd\n",
            ),
            (
                "after a fence under an item",
                "- a\n  ```\n  x\n  ```\nb\n",
                "- a\n  ```\n  x\n  ```\n\nb\n",
            ),
            (
                "after a fence with fence-like text",
                "````\n```js\n- ````\n```\n````\nb\n",
                "````\n```js\n- ````\n```\n````\n\nb\n",
            ),
            (
                "after an MDX comment",
                "{/*\nx\n*/}\nb\n",
                "{/*\nx\n*/}\n\nb\n",
            ),
            (
                "MDX comment on one line",
                "{/* c */}\nb\n",
                "{/* c */}\n\nb\n",
            ),
            ("multibyte", "é\nü | ñ\n", "é\n\nü | ñ\n"),
        ] {
            assert!(only_reformatted(base, side), "{name}");
            assert!(only_reformatted(side, base), "{name}, the other way");
        }
    }

    #[test]
    fn anything_else_is_not() {
        for (name, base, side) in [
            ("letter", "a cat\n", "a bat\n"),
            ("digit", "v1\n", "v2\n"),
            ("punctuation", "a.\n", "a!\n"),
            ("emphasis", "*a*\n", "_a_\n"),
            ("letter next to a blank line", "a\nb\n", "a\n\nc\n"),
            ("space between words", "a b\n", "a  b\n"),
            ("alignment", "|a|\n|---|\n", "|a|\n|:---|\n"),
            ("no-break space", "|a|\n|-|\n|x|\n", "|a|\n|-|\n|\u{a0}x|\n"),
            ("tab in a cell", "|a|\n|-|\n|x|\n", "|a|\n|-|\n|\tx|\n"),
            (
                "spaces in a cell",
                "|a|\n|-|\n|x y|\n",
                "|a|\n|-|\n|x  y|\n",
            ),
            (
                "space at an escaped pipe",
                "|a|\n|-|\n|x\\|y|\n",
                "|a|\n|-|\n|x\\| y|\n",
            ),
            ("cell added", "|a|\n|-|\n|x|\n", "|a|\n|-|\n|x||\n"),
            ("cell text", "|a|\n|-|\n|x|\n", "|a|\n|-|\n|y|\n"),
            ("row order", "|a|\n|-|\n|x|\n|y|\n", "|a|\n|-|\n|y|\n|x|\n"),
            (
                "dashes in a body row",
                "|a|\n|-|\n|--|\n",
                "|a|\n|-|\n|---|\n",
            ),
            ("rows without a table", "| a |\n| b |\n", "| a  |\n| b |\n"),
            ("table indentation", "|a|\n|-|\n", "  |a|\n|-|\n"),
            (
                "table split",
                "|a|\n|-|\n|x|\n|y|\n",
                "|a|\n|-|\n|x|\n\n|y|\n",
            ),
            ("header cut off", "|a|\n|-|\n", "|a|\n\n|-|\n"),
            ("blank in a fence", "```\nx\ny\n```\n", "```\nx\n\ny\n```\n"),
            (
                "blank in a ~~~ fence",
                "~~~\nx\ny\n~~~\n",
                "~~~\nx\n\ny\n~~~\n",
            ),
            (
                "blank in a long fence",
                "````\n```\nx\ny\n````\n",
                "````\n```\nx\n\ny\n````\n",
            ),
            (
                "closer with text",
                "```\n``` a\nx\ny\n```\n",
                "```\n``` a\nx\n\ny\n```\n",
            ),
            ("blank in an open fence", "```\nx\ny\n", "```\nx\n\ny\n"),
            (
                "table in a fence",
                &format!("```\n{}```\n", PAD.0),
                &format!("```\n{}```\n", PAD.1),
            ),
            (
                "fence in a list",
                "- ```\n  x\n  y\n  ```\n",
                "- ```\n  x\n\n  y\n  ```\n",
            ),
            (
                "fence under an item",
                "1. a\n\n     ```\n x\n y\n     ```\n",
                "1. a\n\n     ```\n x\n\n y\n     ```\n",
            ),
            (
                "fence in a quote",
                "> ```\nx\ny\n> ```\n",
                "> ```\nx\n\ny\n> ```\n",
            ),
            (
                "fence that shows a list",
                "- ```\n  - ```\n  x\n  y\n  ```\n",
                "- ```\n  - ```\n  x\n\n  y\n  ```\n",
            ),
            (
                "fence after one its item ended",
                "- ```\n  a\n\nb\n\n```\nx\ny\n```\n",
                "- ```\n  a\n\nb\n\n```\nx\n\ny\n```\n",
            ),
            ("list indentation", "- a\n  - b\n", "- a\n    - b\n"),
            ("code indentation", "a\n\n    x\n", "a\n\n     x\n"),
            (
                "blank in indented code",
                "a\n\n    x\n    y\n",
                "a\n\n    x\n\n    y\n",
            ),
            ("blank before tabbed code", "a\n\tx\n", "a\n\n\tx\n"),
            ("hard break", "a\nb\n", "a  \nb\n"),
            ("line ends", "a\nb\n", "a\r\nb\r\n"),
            (
                "front matter",
                "---\na: 1\nb: 2\n---\n",
                "---\na: 1\n\nb: 2\n---\n",
            ),
            (
                "open front matter",
                "---\na: 1\nb: 2\n",
                "---\na: 1\n\nb: 2\n",
            ),
            (
                "front matter pushed down",
                "---\na: 1\n---\nb\n",
                "\n---\na: 1\n---\nb\n",
            ),
            ("<pre>", "<PRE>\nx\ny\n</PRE>\n", "<PRE>\nx\n\ny\n</PRE>\n"),
            (
                "second <pre> on a line",
                "<pre>a</pre><pre>\nx\ny\n</pre>\n",
                "<pre>a</pre><pre>\nx\n\ny\n</pre>\n",
            ),
            ("comment", "<!--\nx\ny\n-->\n", "<!--\nx\n\ny\n-->\n"),
            (
                "template",
                "<A b={`\nx\ny\n`} />\n",
                "<A b={`\nx\n\ny\n`} />\n",
            ),
            (
                "deeper fence in the fence of an item",
                "- ```md\n  1. item\n      ```js\n      code\n      ```\n  x\n  y\n  ```\n",
                "- ```md\n  1. item\n      ```js\n      code\n      ```\n  x\n\n  y\n  ```\n",
            ),
            (
                "deeper fence line in a fence",
                "```md\n    ```\nx\ny\n```\n",
                "```md\n    ```\nx\n\ny\n```\n",
            ),
            (
                "fence that ends with its item",
                "- a\n  ```\n  b\n```\nx\ny\n```\n",
                "- a\n  ```\n  b\n```\nx\n\ny\n```\n",
            ),
            (
                "text that ends an item and its fence",
                "- a\n  ```\n  b\nc\n  ```\n  x\n  y\n  ```\n",
                "- a\n  ```\n  b\nc\n  ```\n  x\n\n  y\n  ```\n",
            ),
            (
                "fence line in <pre>",
                "<pre>\n```\n</pre>\n\n```\nx\ny\n```\n",
                "<pre>\n```\n</pre>\n\n```\nx\n\ny\n```\n",
            ),
            (
                "fence line in a comment",
                "<!--\n```\n-->\n\n```\nx\ny\n```\n",
                "<!--\n```\n-->\n\n```\nx\n\ny\n```\n",
            ),
            (
                "fence line in an HTML block",
                "<div>\n```\n</div>\n\n```\nx\ny\n```\n",
                "<div>\n```\n</div>\n\n```\nx\n\ny\n```\n",
            ),
            (
                "fence line in front matter",
                "---\na\n```\n---\n```\nx\ny\n```\n",
                "---\na\n```\n---\n```\nx\n\ny\n```\n",
            ),
            (
                "HTML block between two rules",
                "---\n\n<div>\n---\n````\n```js\nx\n````\n",
                "---\n\n<div>\n---\n````\n```js\n\nx\n````\n",
            ),
            (
                "comment closed inside <pre>",
                "<pre>\n<!--\n</pre>\nx\ny\n-->\n",
                "<pre>\n<!--\n</pre>\nx\n\ny\n-->\n",
            ),
            (
                "template as a value",
                "export const a = {\n  b: `\nx\ny\n`,\n};\n",
                "export const a = {\n  b: `\nx\n\ny\n`,\n};\n",
            ),
            (
                "template in a template",
                "<A b={`\n{`q`}\nx\ny\n`} />\n",
                "<A b={`\n{`q`}\nx\n\ny\n`} />\n",
            ),
            (
                "two templates opened on a line",
                "<A b={`${`\nx\ny\n`}`} />\n",
                "<A b={`${`\nx\n\ny\n`}`} />\n",
            ),
            (
                "attribute over two lines",
                "<A b=\"x\ny\" />\n",
                "<A b=\"x\n\ny\" />\n",
            ),
            (
                "exported template",
                "export const a = `\nx\ny\n`;\n",
                "export const a = `\nx\n\ny\n`;\n",
            ),
            (
                "fence line in an MDX comment",
                "{/*\n```\n*/}\n\n```\nx\ny\n```\n\n{/*\n```\n*/}\n",
                "{/*\n```\n*/}\n\n```\nx\n\ny\n```\n\n{/*\n```\n*/}\n",
            ),
            (
                "fence line in a comment in braces",
                "{\n  /*\n```\n  */\n}\n\n```\nx\ny\n```\n\n{/*\n```\n*/}\n",
                "{\n  /*\n```\n  */\n}\n\n```\nx\n\ny\n```\n\n{/*\n```\n*/}\n",
            ),
            (
                "fence line in a comment after an export",
                "export const a = 1; /*\n```\n*/\n\n```\nx\ny\n```\n\n{/*\n```\n*/}\n",
                "export const a = 1; /*\n```\n*/\n\n```\nx\n\ny\n```\n\n{/*\n```\n*/}\n",
            ),
            (
                "blank in an MDX comment",
                "{/*\nx\ny\n*/}\n",
                "{/*\nx\n\ny\n*/}\n",
            ),
        ] {
            assert!(!only_reformatted(base, side), "{name}");
            assert!(!only_reformatted(side, base), "{name}, the other way");
        }
    }

    /// Lines the scan treats in a special way, and any other text.
    fn doc() -> impl Strategy<Value = Vec<String>> {
        let special = proptest::sample::select(vec![
            "",
            " ",
            "    ",
            "\t",
            "\r",
            "|",
            "||",
            "\\|",
            "| a | b |",
            "|a|b|",
            "|---|:-:|",
            "| - | - |",
            "```",
            "~~~~",
            "- ```",
            "> ```",
            "---",
            "+++",
            "<pre>",
            "</pre>",
            "<!--",
            "-->",
            "{/*",
            "*/}",
            "{`",
            "`}",
            "- a",
            "    code",
            "é|ü",
            "\u{feff}---",
        ])
        .prop_map(str::to_owned);
        proptest::collection::vec(prop_oneof![4 => special, 1 => any::<String>()], 0..12)
    }

    /// What no reformat may touch.
    fn ink(text: &str) -> String {
        text.chars()
            .filter(|c| !matches!(c, ' ' | '\t' | '\r' | '\n' | '-'))
            .collect()
    }

    proptest! {
        #![proptest_config(ProptestConfig { failure_persistence: None, ..ProptestConfig::default() })]

        #[test]
        fn a_reformat_keeps_every_other_character(a in doc(), b in doc()) {
            let (a, b) = (a.join("\n"), b.join("\n"));
            prop_assert!(only_reformatted(&a, &a));
            prop_assert_eq!(only_reformatted(&a, &b), only_reformatted(&b, &a));
            if only_reformatted(&a, &b) {
                prop_assert_eq!(ink(&a), ink(&b));
            }
        }

        #[test]
        fn a_new_letter_is_never_a_reformat(lines in doc(), at in any::<proptest::sample::Index>(), front in any::<bool>()) {
            let base = lines.join("\n");
            let mut side = if lines.is_empty() { vec![String::new()] } else { lines };
            let line = at.index(side.len());
            side[line] = if front { format!("q{}", side[line]) } else { format!("{}q", side[line]) };
            prop_assert!(!only_reformatted(&base, &side.join("\n")));
        }
    }
}
