//! Whether two versions of a Markdown file differ only in layout (bead
//! yonk-cw5k9.24): blank lines, and the padding of tables (spaces around a
//! cell, dashes of a `| --- |` row). `yonk resolve` then keeps the other
//! side's deletion of the file.
//!
//! Both versions are cut into [`Token`]s that leave out exactly those things,
//! and the tokens must be equal. Every other line counts byte for byte:
//! indentation, trailing spaces (a hard line break) and `\r` included. Where
//! a blank can carry meaning it counts too: in front matter, code fences,
//! indented code, `<pre>` and the like, comments and template strings. The
//! scan is no Markdown parser. In doubt it protects too much, never too
//! little: a wrong "only reformatted" loses somebody's work.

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
    normal(base) == normal(side)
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

fn normal(text: &str) -> Vec<Token<'_>> {
    let lines: Vec<&str> = text.split('\n').collect();
    let front = front_matter(&lines);
    let (head, body) = lines.split_at(front);
    let mut out: Vec<Token> = head.iter().map(|l| Token::Front(l)).collect();
    let protected = protected(body);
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
    out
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

/// How many lines the front matter at the top takes; all, if nothing ends it.
fn front_matter(lines: &[&str]) -> usize {
    let Some(first) = lines.first() else { return 0 };
    let mark = first.trim_start_matches('\u{feff}').trim_end();
    if mark != "---" && mark != "+++" {
        return 0;
    }
    let end = lines.iter().skip(1).position(|l| l.trim_end() == mark);
    end.map_or(lines.len(), |n| n + 2)
}

/// Text that keeps its blanks: what opens it and what closes it, lower case.
const RAW: [(&str, &str); 9] = [
    ("<pre", "</pre"),
    ("<script", "</script"),
    ("<style", "</style"),
    ("<textarea", "</textarea"),
    ("<!--", "-->"),
    ("{`", "`}"),
    ("=`", "`"),
    ("= `", "`"),
    ("(`", "`"),
];

/// For each line whether blanks count in it: it opens, closes or is inside a
/// code fence or a [`RAW`] region. What is never closed runs to the end.
fn protected(lines: &[&str]) -> Vec<bool> {
    // A fence at the top level, and one inside a list or a quote. Without a
    // parser nobody knows which of the two a line belongs to, so both count.
    let (mut top, mut nested) = (None, None);
    let mut raw = None;
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        let before = top.is_some() || nested.is_some() || raw.is_some();
        let flat = line.trim_start_matches(' ');
        let flat = (line.len() - flat.len() <= 3).then_some(flat);
        let opened = [
            step(&mut top, flat, flat),
            step(
                &mut nested,
                Some(strip_containers(line)),
                Some(line.trim_start_matches([' ', '\t', '>'])),
            ),
        ];
        raw = raw_after(raw, line);
        let after = opened.contains(&true) || raw.is_some();
        out.push(before || after);
    }
    out
}

/// A code fence's character and length.
type Fence = (char, usize);

/// Moves `fence` over one line, given the line as it may open a fence and as
/// it may close one. True while the fence is open.
fn step(fence: &mut Option<Fence>, opener: Option<&str>, closer: Option<&str>) -> bool {
    match *fence {
        None => {
            *fence = opener
                .and_then(marks)
                .and_then(|(f, info)| (f.0 == '~' || !info.contains('`')).then_some(f))
        }
        Some((ch, len)) => {
            let closes = closer
                .and_then(marks)
                .is_some_and(|((c, n), rest)| c == ch && n >= len && is_blank(rest));
            if closes {
                *fence = None;
            }
        }
    }
    fence.is_some()
}

/// The fence `text` starts with, and what follows it.
fn marks(text: &str) -> Option<(Fence, &str)> {
    let ch = text.chars().next().filter(|c| matches!(c, '`' | '~'))?;
    let rest = text.trim_start_matches(ch);
    let len = text.len() - rest.len();
    (len >= 3).then_some(((ch, len), rest))
}

/// `line` without indentation, quote marks and list markers.
fn strip_containers(line: &str) -> &str {
    let mut rest = line;
    loop {
        rest = rest.trim_start_matches([' ', '\t', '>']);
        let digits = rest.trim_start_matches(|c: char| c.is_ascii_digit());
        let marked = if digits.len() < rest.len() {
            digits.strip_prefix(['.', ')'])
        } else {
            rest.strip_prefix(['-', '*', '+'])
        };
        match marked {
            Some(r) if r.starts_with([' ', '\t']) => rest = r,
            _ => return rest,
        }
    }
}

/// The closer of the [`RAW`] region still open after `line`, given the one
/// open before it.
fn raw_after(mut open: Option<&'static str>, line: &str) -> Option<&'static str> {
    let lower = line.to_ascii_lowercase();
    let mut rest = lower.as_str();
    loop {
        if let Some(closer) = open {
            let Some((_, after)) = rest.split_once(closer) else {
                return open;
            };
            rest = after;
        }
        // The first opener of the line: the one with the least text before it.
        let (_, after, closer) = RAW
            .iter()
            .filter_map(|(o, c)| rest.split_once(o).map(|(pre, post)| (pre.len(), post, *c)))
            .min_by_key(|(at, ..)| *at)?;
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
                "exported template",
                "export const a = `\nx\ny\n`;\n",
                "export const a = `\nx\n\ny\n`;\n",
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
