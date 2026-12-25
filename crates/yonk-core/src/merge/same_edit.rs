//! An edit both sides made, where one side went further: every change of the
//! smaller side is in the larger side too, unchanged and at the same place in
//! base. The larger side is then the result, as its author wrote it. Asked
//! about the whole file, before it is split.
//!
//! The changes are compared, not the files' lines: a line that is somewhere in
//! the larger side proves nothing. Without a base there are no changes to
//! compare (a line only one side has may be one the other removed), so a file
//! both sides added stays a conflict. So does everything in doubt, and a longer
//! insertion inside a function ([`longer_insert_in_body`]).

use super::{code_line, line};
use crate::{EntityKind, Language};
use std::collections::HashMap;
use std::ops::Range;

pub(super) fn merge(
    [base, ours, theirs]: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
) -> Option<String> {
    if base.trim().is_empty() {
        return None;
    }
    let base_lines: Vec<&str> = base.split_inclusive('\n').collect();
    let ours = Side::new(base, ours, opts);
    let theirs = Side::new(base, theirs, opts);
    let (small, large) = if holds(&base_lines, &ours, &theirs, lang) {
        (ours, theirs)
    } else if holds(&base_lines, &theirs, &ours, lang) {
        (theirs, ours)
    } else {
        return None;
    };
    (!longer_insert_in_body(lang, base, &base_lines, &small, &large)).then(|| large.text.to_owned())
}

/// Whether both sides only inserted lines at one place inside a function, one
/// of them more than the other. `yonk why` calls that conflict `nested_insert`
/// and sends it to `yonk restack` or a person: it is what a branch stacked on
/// a squash-merged one looks like. A base that doesn't parse is in doubt.
fn longer_insert_in_body(
    lang: Language,
    base: &str,
    base_lines: &[&str],
    small: &Side,
    large: &Side,
) -> bool {
    let mut places = small
        .hunks
        .iter()
        .filter(|(at, new)| {
            at.is_empty()
                && large
                    .hunks
                    .iter()
                    .any(|(a, l)| a == at && l.len() > new.len())
        })
        .map(|(at, _)| {
            base_lines
                .iter()
                .take(at.start)
                .map(|l| l.len())
                .sum::<usize>()
        })
        .peekable();
    if places.peek().is_none() {
        return false;
    }
    let Ok(units) = crate::parse::parse_entities(lang, base) else {
        return true;
    };
    places.any(|at| {
        units.iter().any(|u| {
            matches!(u.kind, EntityKind::Function | EntityKind::Method)
                && u.span.start < at
                && at < u.span.end
        })
    })
}

/// One side: its lines, and its changes as (base lines, their new lines).
struct Side<'a> {
    text: &'a str,
    lines: Vec<&'a str>,
    hunks: Vec<(Range<usize>, Range<usize>)>,
}

impl<'a> Side<'a> {
    fn new(base: &str, text: &'a str, opts: &line::MergeOptions) -> Self {
        Side {
            text,
            lines: text.split_inclusive('\n').collect(),
            hunks: line::diff_ranges(base, text, opts.diff_algorithm),
        }
    }

    /// How often each line is there, whatever its indentation.
    fn counts(&self) -> HashMap<&'a str, usize> {
        let mut counts = HashMap::with_capacity(self.lines.len());
        for line in &self.lines {
            *counts.entry(line.trim()).or_default() += 1;
        }
        counts
    }
}

/// Whether every change of `small` is in `large`: a change of exactly the same
/// base lines (an overlapping or wider one is a different edit) whose new
/// lines hold the smaller change's.
fn holds(base: &[&str], small: &Side, large: &Side, lang: Language) -> bool {
    if small.hunks.is_empty() {
        return false;
    }
    let mut gone = Vec::new();
    for (at, new) in &small.hunks {
        let Ok(i) = large
            .hunks
            .binary_search_by_key(&(at.start, at.end), |(a, _)| (a.start, a.end))
        else {
            return false;
        };
        let (Some(removed), Some(s), Some(l)) = (
            base.get(at.clone()),
            small.lines.get(new.clone()),
            large.lines.get(large.hunks[i].1.clone()),
        ) else {
            return false;
        };
        let around = [
            base.get(..at.start).unwrap_or_default(),
            base.get(at.end..).unwrap_or_default(),
        ];
        if !contains(around, s, l, lang) {
            return false;
        }
        gone.extend(removed.iter().filter_map(|r| code_line(r)));
    }
    if gone.is_empty() {
        return true;
    }
    // A line the smaller side removed and the larger one kept, moved or
    // indented is a change the larger side doesn't have. Also when both
    // removed it here: the larger may have it further down.
    let (small, large) = (small.counts(), large.counts());
    let count = |side: &HashMap<&str, usize>, line| side.get(line).copied().unwrap_or(0);
    gone.iter().all(|r| count(&large, r) <= count(&small, r))
}

/// Whether the new lines `l` are the new lines `s` with only whole pieces of
/// code before and after them, so that `s` means the same in both. `above`
/// and `below` are the lines of base before and after the change.
fn contains([above, below]: [&[&str]; 2], s: &[&str], l: &[&str], lang: Language) -> bool {
    if s == l {
        return true;
    }
    // One side deleted lines that the other replaced: two different edits.
    // (`s` may be empty here, and `windows` panics on 0.)
    if !s.iter().any(|x| code_line(x).is_some()) {
        return false;
    }
    let mut found = l.windows(s.len()).enumerate().filter(|(_, w)| *w == s);
    let (Some((at, _)), None) = (found.next(), found.next()) else {
        return false;
    };
    let (pre, post) = (&l[..at], &l[at + s.len()..]);
    // `}` and `class B {` before the same method put it in another class, and
    // `/*` before it with `*/` after it turns it into a comment.
    if ![pre, s, post].into_iter().all(balanced) {
        return false;
    }
    let has_text = |lines: &[&str]| lines.iter().any(|x| !x.trim().is_empty());
    if has_text(pre) {
        if ends_open(pre)
            || binds_previous(first_code(s, lang).unwrap_or_default(), lang)
            || starts_a_call(pre, s, lang)
            || takes_over(pre, s, lang)
        {
            return false;
        }
        // A decorator or `if (x)` of base right above the change now belongs
        // to the larger side's extra lines. So does the rest of an expression
        // that base leaves open there.
        if waits_for_code(above)
            || in_go_directive(above)
            || last_code(above, lang).is_some_and(ends_in_operator)
        {
            return false;
        }
    }
    // Both added `@cached` above `f`, and the larger side also a new `g`
    // between them: the decorator is now on `g`. An operator after `s`, in the
    // extra lines or in base below them, is the same doubt: `and active` below
    // `or is_manager` now limits the larger side's `or is_staff` instead.
    let continued = |x| first_code(x, lang).is_some_and(|c| continues_expression(c, lang));
    !(has_text(post)
        && (ends_open(s)
            || continued(post)
            || continued(below)
            || takes_over(post, below, lang)
            || starts_a_call(s, post, lang)
            || starts_a_call(post, below, lang)))
}

/// Whether the first code in `after` may be in a block of `extra`, the larger
/// side's extra lines before it, or be a further branch of a statement there.
/// Python has no brackets to count, so indentation tells: `return x` below a
/// new `def b():` is no longer in the function above that. Code after the first
/// one can only belong to `extra` if that does.
fn takes_over(extra: &[&str], after: &[&str], lang: Language) -> bool {
    let Some((line, code)) = first_code_line(after, lang) else {
        return false;
    };
    let branch = is_branch(code);
    extra.iter().filter(|x| !x.trim().is_empty()).any(|x| {
        let (x, limit) = (indent(x), indent(line));
        x < limit || (branch && x == limit)
    })
}

/// Whether a line is a comment from its start. `//` divides in Python.
fn line_comment(line: &str, lang: Language) -> bool {
    line.starts_with('#') || (line.starts_with("//") && lang != Language::Python)
}

/// The first code in `lines`, from there to the end of its line: after blank
/// lines and comments.
fn first_code<'a>(lines: &[&'a str], lang: Language) -> Option<&'a str> {
    first_code_line(lines, lang).map(|(_, code)| code)
}

/// The whole line that holds the [`first_code`], and that code.
fn first_code_line<'a>(lines: &[&'a str], lang: Language) -> Option<(&'a str, &'a str)> {
    let mut in_comment = false;
    for line in lines {
        let mut rest = line.trim();
        loop {
            if in_comment {
                let Some((_, after)) = rest.split_once("*/") else {
                    break;
                };
                rest = after.trim_start();
                in_comment = false;
            }
            if rest.is_empty() || line_comment(rest, lang) {
                break;
            }
            let Some(comment) = rest.strip_prefix("/*") else {
                return Some((line, rest));
            };
            rest = comment;
            in_comment = true;
        }
    }
    None
}

/// The last line with code in `lines`, trimmed: before blank lines and
/// comments.
fn last_code<'a>(lines: &[&'a str], lang: Language) -> Option<&'a str> {
    let mut in_comment = false;
    for line in lines.iter().rev().map(|l| l.trim()) {
        in_comment |= line.ends_with("*/");
        if in_comment {
            let Some((code, _)) = line.rsplit_once("/*") else {
                continue;
            };
            in_comment = false;
            if code.trim().is_empty() {
                continue;
            }
        }
        if !line.is_empty() && !line_comment(line, lang) {
            return Some(line);
        }
    }
    None
}

/// Whether the code in `after` starts with a bracket or template that the last
/// line of `before` may take as its arguments or index: JavaScript without
/// semicolons. Not after a line that is clearly complete, as in a list of rows.
fn starts_a_call(before: &[&str], after: &[&str], lang: Language) -> bool {
    first_code(after, lang).is_some_and(|c| c.starts_with(['(', '[', '`']))
        && last_code(before, lang).is_some_and(|c| !c.ends_with([',', ';', '{', '}', '(', '[']))
}

/// The width of a line's leading blanks.
fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// Whether the lines close every bracket, block comment and multi-line string
/// they open, and none they don't. Brackets in strings and comments count as
/// well, which can only refuse more. Single quotes don't: "aren't".
fn balanced(lines: &[&str]) -> bool {
    let mut open = Vec::new();
    for c in lines.iter().flat_map(|l| l.chars()) {
        match c {
            '(' => open.push(')'),
            '[' => open.push(']'),
            '{' => open.push('}'),
            ')' | ']' | '}' if open.pop() != Some(c) => return false,
            _ => {}
        }
    }
    let count = |mark: &str| lines.iter().map(|l| l.matches(mark).count()).sum::<usize>();
    open.is_empty()
        && ["`", "\"\"\"", "'''"].iter().all(|m| count(m) % 2 == 0)
        && count("/*") == count("*/")
}

/// The word a line starts with, or `""`.
fn first_word(line: &str) -> &str {
    let line = line.trim_start();
    let end = line
        .find(|c: char| !(c.is_alphanumeric() || c == '_'))
        .unwrap_or(line.len());
    &line[..end]
}

/// Whether the last piece of code in `lines` may belong to the code after it.
/// Its last line alone doesn't tell: a decorator over several lines ends in
/// `)`. In doubt, it does.
fn ends_open(lines: &[&str]) -> bool {
    let Some((head, last)) = last_piece(lines) else {
        return true;
    };
    binds_next(last)
        || head.starts_with(['@', '(', '['])
        || head.starts_with("#[")
        // A block is complete at its `}`, a header at its `)` is not.
        || (leaves_or_opens(head) && !last.ends_with('}'))
        || in_decorator(lines)
}

/// Whether `lines` end in a decorator, or in the header of a statement without
/// its body. Unlike [`ends_open`] this is asked about the code around a change,
/// so an open bracket or block, or a comment, is no reason to refuse.
fn waits_for_code(lines: &[&str]) -> bool {
    let Some((head, last)) = last_piece(lines) else {
        return false;
    };
    let header = |x| matches!(control_word(x), "if" | "for" | "while" | "else" | "do");
    head.starts_with('@')
        || head.starts_with("#[")
        || in_decorator(lines)
        || ((header(head) || header(last)) && !last.ends_with(['{', '}', ':', ';', '(', ',']))
}

/// Whether only blank lines and `//` comments follow a `//go:` directive at the
/// end of `lines`: it applies to the declaration after it, like a decorator.
fn in_go_directive(lines: &[&str]) -> bool {
    lines
        .iter()
        .rev()
        .map(|l| l.trim())
        .take_while(|l| l.is_empty() || l.starts_with("//"))
        .any(|l| l.starts_with("//go:"))
}

/// The first and last line, trimmed, of the last piece of code in `lines`: it
/// starts where the brackets closed at its end were opened. `None` if there is
/// no code or that place isn't in `lines`.
fn last_piece<'a>(lines: &[&'a str]) -> Option<(&'a str, &'a str)> {
    let mut last = None;
    let mut closed = 0usize;
    for line in lines.iter().rev().map(|l| l.trim()) {
        if line.is_empty() {
            continue;
        }
        let last = *last.get_or_insert(line);
        for c in line.chars().rev() {
            match c {
                ')' | ']' | '}' => closed += 1,
                '(' | '[' | '{' => closed = closed.saturating_sub(1),
                _ => {}
            }
        }
        if closed == 0 {
            return Some((line, last));
        }
    }
    None
}

/// Whether nothing after the last decorator is indented like it, except
/// closing brackets: then the lines after it are still its arguments. This
/// also sees one with brackets in its strings, which [`last_piece`] miscounts.
fn in_decorator(lines: &[&str]) -> bool {
    let starts = |l: &&str| l.trim_start().starts_with('@') || l.trim_start().starts_with("#[");
    let Some(at) = lines.iter().rposition(starts) else {
        return false;
    };
    let (decorator, after) = (lines[at], &lines[at + 1..]);
    after.iter().all(|l| {
        let code = l.trim();
        code.is_empty() || code.starts_with([')', ']', '}']) || indent(l) > indent(decorator)
    })
}

/// The first word of a line after any closing brackets: `else` in `} else`.
fn control_word(line: &str) -> &str {
    first_word(line.trim_start_matches(|c: char| c.is_whitespace() || ")]}".contains(c)))
}

/// Whether a line starts a statement that opens or leaves a block.
fn leaves_or_opens(line: &str) -> bool {
    matches!(
        control_word(line),
        "if" | "for"
            | "while"
            | "else"
            | "do"
            | "return"
            | "break"
            | "continue"
            | "throw"
            | "raise"
    )
}

/// Whether a line may belong to the code after it: a decorator, attribute or
/// comment, a statement that opens or leaves a block, or half an expression.
fn binds_next(line: &str) -> bool {
    let line = line.trim();
    ["@", "#", "//", "/*", "*"]
        .iter()
        .any(|p| line.starts_with(p))
        || leaves_or_opens(line)
        || line.ends_with([':', '(', '[', '{', '/'])
        || ends_in_operator(line)
}

/// Whether a line ends in an operator, so that its expression goes on in the
/// next line. A comment after the operator doesn't hide it.
fn ends_in_operator(line: &str) -> bool {
    let ends = |code: &str| {
        let code = code.trim_end();
        let word = code
            .rsplit(|c: char| !(c.is_alphanumeric() || c == '_'))
            .next()
            .unwrap_or_default();
        code.ends_with([
            '=', '+', '-', '*', '/', '%', '&', '|', '^', '?', '.', '\\', '<', '>',
        ]) || is_operator_word(word)
            || matches!(word, "not" | "if" | "else")
    };
    (ends(line) && !line.ends_with("*/"))
        || ["//", " #", "/*"]
            .iter()
            .filter_map(|mark| line.split_once(mark))
            .any(|(code, _)| ends(code))
}

/// Whether a word stands between the two halves of an expression or type.
fn is_operator_word(word: &str) -> bool {
    matches!(
        word,
        "and" | "or" | "in" | "is" | "as" | "instanceof" | "satisfies" | "extends"
    )
}

/// Whether a line may go on with the expression before it: it starts with an
/// operator, or is a further call of a chain (but not `...rest`). With other
/// code before it, its operand is another one: `and c` after `or b` is not
/// `and c` after `a`. A sign, `*args` or `<Tag>` looks the same and is in
/// doubt.
fn continues_expression(line: &str, lang: Language) -> bool {
    let line = line.trim();
    if line.starts_with([
        '?', ':', '&', '|', '+', '-', '*', '/', '%', '^', '<', '>', '=',
    ]) || (line.starts_with('.') && !line.starts_with(".."))
        || ["!=", "!in ", "!is ", "@ "]
            .iter()
            .any(|p| line.starts_with(p))
    {
        return true;
    }
    match first_word(line) {
        // `if x else y` and the `if x` of a comprehension or match arm, unless
        // it is clearly the header of a statement.
        "if" => {
            let opens = if lang == Language::Python { ':' } else { '{' };
            !line.ends_with(opens) || line.contains(" else ") || line.contains("=>")
        }
        "not" => line.split_whitespace().nth(1) == Some("in"),
        word => is_operator_word(word),
    }
}

/// Whether a line may belong to the code before it: the rest of an expression,
/// or a further branch of a statement, which an `if` or `try` put before it
/// would take over.
fn binds_previous(line: &str, lang: Language) -> bool {
    continues_expression(line, lang) || is_branch(line)
}

/// Whether a line is a further branch of the statement before it, or the end of
/// a `do` loop: `while (x);`.
fn is_branch(line: &str) -> bool {
    match first_word(line) {
        "else" | "elif" | "except" | "catch" | "finally" => true,
        "while" => line.contains(';'),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::DiffAlgorithm;

    /// The rule's own answer, the same in both side orders and with both
    /// diffs. Asked directly: in a whole merge another rule or check could
    /// hide a missing guard.
    fn ask(base: &str, small: &str, large: &str) -> Option<String> {
        ask_in(Language::TypeScript, base, small, large)
    }

    fn ask_in(lang: Language, base: &str, small: &str, large: &str) -> Option<String> {
        let mut answers = Vec::new();
        for diff_algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            for texts in [[base, small, large], [base, large, small]] {
                answers.push(merge(texts, &opts, lang));
            }
        }
        assert!(answers.iter().all(|a| *a == answers[0]), "{answers:?}");
        answers.swap_remove(0)
    }

    #[test]
    fn takes_the_larger_side() {
        for (name, base, small, large) in [
            ("lines after", "a\nb\nc\n", "a\nx\nc\n", "a\nx\ny\nc\n"),
            ("lines before", "a\nb\nc\n", "a\nx\nc\n", "a\ny\nx\nc\n"),
            ("both", "a\nb\nc\n", "a\nx\nc\n", "a\ny\nx\nz\nc\n"),
            ("added", "a\nc\n", "a\nx\nc\n", "a\nx\ny\nc\n"),
            (
                "the same deletion",
                "a\nb\nc\nd\n",
                "a\nc\nd\n",
                "a\nc\ne\n",
            ),
            ("a change elsewhere", "a\nb\nc\n", "x\nb\nc\n", "x\nb\ny\n"),
            (
                "whole blocks",
                "a\n",
                "a\nf()\n",
                "a\nif (b) {\n  c\n}\nf()\n",
            ),
            (
                "a decorated function",
                "a\n",
                "a\n@c(\n  n,\n)\ndef f\n",
                "a\n@c(\n  n,\n)\ndef f\ng\n",
            ),
            (
                "whole branches",
                "a\n",
                "a\nf()\n",
                "a\nif (b) {\n  c\n} else {\n  d\n}\nf()\n",
            ),
            (
                "in a block of base",
                "if (a) {\nb\n}\n",
                "if (a) {\nx\n}\n",
                "if (a) {\ny\nx\n}\n",
            ),
        ] {
            assert_eq!(ask(base, small, large).as_deref(), Some(large), "{name}");
        }
    }

    #[test]
    fn declines_every_doubt() {
        for (name, base, small, large) in [
            ("no base", "", "a\n", "a\nb\n"),
            ("a blank base", "\n \n", "a\n", "a\nb\n"),
            ("no change", "a\n", "a\n", "a\nb\n"),
            ("changed again", "a\nb\nc\n", "a\nx\nc\n", "a\ny\nz\nc\n"),
            ("one line missing", "a\nc\n", "a\nx\ny\nc\n", "a\nx\nc\nd\n"),
            (
                "not in one run",
                "a\nc\n",
                "a\nx\ny\nc\n",
                "a\nx\nz\ny\nc\n",
            ),
            ("found twice", "a\nc\n", "a\nx\nc\n", "a\nx\nz\nx\nc\n"),
            ("deleted, replaced", "a\nb\nc\n", "a\nc\n", "a\nx\nc\n"),
            ("only brackets", "a\nc\n", "a\n}\nc\n", "a\n}\nx\nc\n"),
            ("another place", "a\nb\nc\n", "a\nx\nb\nc\n", "a\nb\nx\nc\n"),
            (
                "a wider change",
                "a\nb\nc\nd\n",
                "a\nx\nc\nd\n",
                "a\nx\nd\n",
            ),
            ("a change each", "a\nb\nc\n", "x\nb\ny\n", "x\nz\nb\nc\n"),
            (
                "brought back",
                "a\nb()\nc\n",
                "a\nx\nc\n",
                "a\n b()\nx\nc\n",
            ),
            (
                "moved",
                "a\nb()\nc\nd\n",
                "a\nx\nc\nd\n",
                "a\nx\ny\nc\n b()\nd\n",
            ),
            (
                "deleted, moved",
                "a\nb()\nc\nd\ne\n",
                "a\nc\nd\ne\n",
                "a\nc\nd\nb()\ne\n",
            ),
            ("a smaller indent", "a\n", "a\n  m\n", "a\nclass B\n  m\n"),
            (
                "another class",
                "a {\n}\n",
                "a {\n  m\n}\n",
                "a {\n}\nb {\n  m\n}\n",
            ),
            ("crossed brackets", "a\n", "a\nm\n", "a\n}\nb {\nm\n"),
            ("in a comment", "a\n", "a\nm\n", "a\n/*\nm\n*/\n"),
            ("in a string", "a\n", "a\nm\n", "a\nx = \"\"\"\nm\n\"\"\"\n"),
            ("in a template", "a\n", "a\nm\n", "a\nf`\nm\n`\n"),
            (
                "a decorator",
                "a\ndef f\n",
                "a\n@c\ndef f\n",
                "a\n@c\ndef g\ndef f\n",
            ),
            ("a comment", "a\nf\n", "a\n// f\nf\n", "a\n// f\ng\nf\n"),
            ("after a decorator", "a\n", "a\nf\n", "a\n@c\nf\n"),
            ("after a return", "a\n", "a\nf\n", "a\nreturn 1;\nf\n"),
            ("after a header", "a\n", "a\nf()\n", "a\nif (x)\nf()\n"),
            (
                "after an `} else`",
                "a\nq();\n",
                "a\nf();\n",
                "a\nif (a) {\n  b();\n} else\nf();\n",
            ),
            (
                "after an `} else if`",
                "a\nq();\n",
                "a\nf();\n",
                "a\nif (a) {\n  b();\n} else if (x)\nf();\n",
            ),
            (
                "ends in an `} else`",
                "a\nq();\n",
                "a\nif (a) {\n  b();\n} else\nq();\n",
                "a\nif (a) {\n  b();\n} else\nf();\nq();\n",
            ),
            (
                "after a header of several lines",
                "a\nq();\n",
                "a\nf();\n",
                "a\nif (\n  x\n)\nf();\n",
            ),
            (
                "a long decorator",
                "a\ndef f\n",
                "a\n@c(\n  n=3,\n)\ndef f\n",
                "a\n@c(\n  n=3,\n)\ndef g\ndef f\n",
            ),
            (
                "a long decorator, blank line",
                "a\ndef f\n",
                "a\n@c(\n  n=3,\n)\n\ndef f\n",
                "a\n@c(\n  n=3,\n)\n\ndef g\ndef f\n",
            ),
            (
                "a long decorator, not indented",
                "a\ndef f\n",
                "a\n@c([\nn,\n])\ndef f\n",
                "a\n@c([\nn,\n])\ndef g\ndef f\n",
            ),
            (
                "a long decorator, brackets in strings",
                "a\ndef f\n",
                "a\n@c(\n  \":)\",\n  \":(\",\n)\ndef f\n",
                "a\n@c(\n  \":)\",\n  \":(\",\n)\ndef g\ndef f\n",
            ),
            (
                "a decorator with its brackets below",
                "a\nf\n",
                "a\n@C\n(n = 3)\nf\n",
                "a\n@C\n(n = 3)\ng\nf\n",
            ),
            (
                "a long attribute",
                "a\nfn f\n",
                "a\n#[c(\n  n,\n)]\nfn f\n",
                "a\n#[c(\n  n,\n)]\nfn g\nfn f\n",
            ),
            (
                "after a long decorator",
                "a\n",
                "a\nf\n",
                "a\n@c(\n  n=3,\n)\nf\n",
            ),
            (
                "under a decorator of base",
                "@c\nf\n",
                "@c\nx\n",
                "@c\ng\nx\n",
            ),
            (
                "under a long decorator of base",
                "@c(\n  n=3,\n)\nf\n",
                "@c(\n  n=3,\n)\nx\n",
                "@c(\n  n=3,\n)\ng\nx\n",
            ),
            (
                "under a header of base",
                "if (a)\nf\n",
                "if (a)\nx\n",
                "if (a)\ng\nx\n",
            ),
            (
                "a call in another chain",
                "a\n.b()\n",
                "a\n.c()\n",
                "a\n.b2()\nd\n.c()\n",
            ),
            ("half an expression", "a\n", "a\nf\n", "a\nx =\nf\n"),
            (
                "another `if`",
                "if a\n",
                "if a\nelse b\n",
                "if a\nc\nelse b\n",
            ),
        ] {
            assert_eq!(ask(base, small, large), None, "{name}");
        }
    }

    /// The shared line goes on with an expression, and the larger side has
    /// another operand before it.
    #[test]
    fn declines_an_operator_after_other_code() {
        for rest in [
            "&& c",
            "|| c",
            "?? c",
            "? c",
            ": c",
            "+ c",
            "- c",
            "* c",
            "/ c",
            "% c",
            "| c",
            "& c",
            "^ c",
            "< c",
            "> c",
            "<= c",
            ">= c",
            "== c",
            "!== c",
            "!= c",
            "= c",
            "<< c",
            "?.c()",
            ".c()",
            "in c",
            "instanceof C",
            "as C",
            "satisfies C",
            "// why\n&& c",
            "/* why\n * so */\n&& c",
            "/* why */ && c",
        ] {
            let small = format!("a\nb\n{rest}\n");
            let large = format!("a\nb\nd\n{rest}\n");
            assert_eq!(
                ask_in(Language::TypeScript, "a\nb\n", &small, &large),
                None,
                "{rest}"
            );
        }
        for rest in [
            "and c",
            "or c",
            "in c",
            "not in c",
            "is c",
            "is not c",
            "if c else d",
            "if c",
            "if c else {1:",
            "// 2",
            "@ c",
            "# why\nand c",
        ] {
            let small = format!("a\nb\n{rest}\n");
            let large = format!("a\nb\nd\n{rest}\n");
            assert_eq!(
                ask_in(Language::Python, "a\nb\n", &small, &large),
                None,
                "{rest}"
            );
        }
    }

    /// The same with the operator on another line than the first shared one.
    #[test]
    fn declines_an_operator_around_the_change() {
        for (name, lang, base, small, large) in [
            (
                "the extra line",
                Language::TypeScript,
                "a\n",
                "a\nx\n",
                "a\nx\n|| y\n",
            ),
            (
                "the line below",
                Language::TypeScript,
                "a\n|| b\n&& c\n",
                "a\n|| x\n&& c\n",
                "a\n|| x\n|| y\n&& c\n",
            ),
            (
                "the line below, no operator between",
                Language::TypeScript,
                "a\nb\n// why\n&& c\n",
                "a\nx\n// why\n&& c\n",
                "a\nx\ny\n// why\n&& c\n",
            ),
            (
                "a call below",
                Language::TypeScript,
                "a\nb\n.c()\n",
                "a\nx\n.c()\n",
                "a\nx\ny\n.c()\n",
            ),
            (
                "at the end of the line before",
                Language::Python,
                "a or\nb\n",
                "a or\nx\n",
                "a or\ny and\nx\n",
            ),
            (
                "at the end, with a comment",
                Language::Python,
                "a or\nb\n",
                "a or\nx\n",
                "a or\ny and  # why\nx\n",
            ),
            (
                "at the end of the shared line",
                Language::Python,
                "a or\nb\n",
                "a or\nx and\nb\n",
                "a or\nx and\ny or\nb\n",
            ),
            (
                "at the end of the line above",
                Language::TypeScript,
                "[a ||\nb,\n]\n",
                "[a ||\nx,\n]\n",
                "[a ||\ny,\nx,\n]\n",
            ),
            (
                "at the end of the line above, comments between",
                Language::TypeScript,
                "[a || // one\n/* two\n three */\nb,\n]\n",
                "[a || // one\n/* two\n three */\nx,\n]\n",
                "[a || // one\n/* two\n three */\ny,\nx,\n]\n",
            ),
            (
                "arguments",
                Language::TypeScript,
                "a\n",
                "a\n(x)\n",
                "a\ny\n(x)\n",
            ),
        ] {
            assert_eq!(ask_in(lang, base, small, large), None, "{name}");
        }
    }

    /// What base has below the change (or the shared lines themselves) would be
    /// in another block, function or statement of the larger side.
    #[test]
    fn declines_code_that_moves_to_another_block() {
        use Language as L;
        for (name, lang, base, small, large) in [
            (
                "a lost `return`",
                L::Python,
                "def q():\n    x = 1\n    return x\n",
                "def a():\n    x = 2\n    return x\n",
                "def a():\n    x = 2\n\ndef b():\n    x = 3\n    return x\n",
            ),
            (
                "a lost `return`, other parameters",
                L::Python,
                "def q(n):\n    x = 1\n    return x\n",
                "def q(n, m):\n    x = 2\n    return x\n",
                "def q(n, m):\n    x = 2\n\ndef b():\n    x = 3\n    return x\n",
            ),
            (
                "a lost `return` below a comment",
                L::Python,
                "def q():\n    x = 1\n# why\n    return x\n",
                "def a():\n    x = 2\n# why\n    return x\n",
                "def a():\n    x = 2\ndef b():\n    x = 3\n# why\n    return x\n",
            ),
            (
                "the rest of a `with`",
                L::Python,
                "with q:\n    x()\n    z()\n",
                "with a:\n    y()\n    z()\n",
                "with a:\n    y()\nwith b:\n    y2()\n    z()\n",
            ),
            (
                "a moved `else`",
                L::Python,
                "if q():\n    z()\nelse:\n    c()\n",
                "if a():\n    b()\nelse:\n    c()\n",
                "if a():\n    b()\nif r():\n    d()\nelse:\n    c()\n",
            ),
            (
                "a moved `else` in a function",
                L::Python,
                "def f():\n    if q():\n        z()\n    else:\n        c()\n",
                "def f():\n    if a():\n        b()\n    else:\n        c()\n",
                "def f():\n    if a():\n        b()\n    if r():\n        d()\n    else:\n        c()\n",
            ),
            (
                "a moved `elif`",
                L::Python,
                "if q():\n    z()\nelif e:\n    c()\n",
                "if a():\n    b()\nelif e:\n    c()\n",
                "if a():\n    b()\nif r():\n    d()\nelif e:\n    c()\n",
            ),
            (
                "a moved `except`",
                L::Python,
                "try:\n    z()\nexcept E:\n    c()\n",
                "with a:\n    b()\nexcept E:\n    c()\n",
                "with a:\n    b()\ntry:\n    d()\nexcept E:\n    c()\n",
            ),
            (
                "a moved `finally`",
                L::Python,
                "q()\nz()\nfinally:\n    c()\n",
                "a()\nb()\nfinally:\n    c()\n",
                "a()\nb()\ntry:\n    d()\nfinally:\n    c()\n",
            ),
            (
                "the `else` of a `for`",
                L::Python,
                "for x in q:\n    z()\nelse:\n    c()\n",
                "for x in a:\n    b()\nelse:\n    c()\n",
                "for x in a:\n    b()\nfor x in r:\n    d()\nelse:\n    c()\n",
            ),
            (
                "a moved `else` after a `}`",
                L::TypeScript,
                "if (q) {\n  z\n}\nelse {\n  c\n}\n",
                "if (a) {\n  b\n}\nelse {\n  c\n}\n",
                "if (a) {\n  b\n}\nif (r) {\n  d\n}\nelse {\n  c\n}\n",
            ),
            (
                "a moved end of a `do` loop",
                L::TypeScript,
                "do {\n  q\n}\nwhile (x);\n",
                "do {\n  a;\n  b\n}\nwhile (x);\n",
                "do {\n  a;\n  b\n}\ndo {\n  d\n}\nwhile (x);\n",
            ),
            (
                "shared lines below a comment, in another function",
                L::Python,
                "def q():\n    a\n",
                "def q():\n    a\n# why\n    b\n",
                "def q():\n    a\ndef r():\n    c\n# why\n    b\n",
            ),
        ] {
            assert_eq!(ask_in(lang, base, small, large), None, "{name}");
        }
    }

    #[test]
    fn declines_code_under_a_go_directive() {
        for (between, want) in [
            ("//go:embed a.txt\n", false),
            ("//go:embed a.txt\n// Text.\n\n", false),
            ("//go:embed a.txt\nvar p string\n\n", true),
            ("// Text.\n", true),
        ] {
            let file = |vars: &str| format!("package p\n\n{between}{vars}");
            let large = file("var y string\nvar x string\n");
            let got = ask_in(
                Language::Go,
                &file("var q string\n"),
                &file("var x string\n"),
                &large,
            );
            assert_eq!(got, want.then_some(large), "{between}");
        }
    }

    #[test]
    fn no_operator_is_no_doubt() {
        for (name, lang, base, small, large) in [
            (
                "an `if` block",
                Language::TypeScript,
                "a;\n",
                "a;\nif (x) {\n  y;\n}\n",
                "a;\nb;\nif (x) {\n  y;\n}\n",
            ),
            (
                "a Python `if` block",
                Language::Python,
                "a\n",
                "a\nif x:\n    y\n",
                "a\nb\nif x:\n    y\n",
            ),
            (
                "a word that starts like an operator",
                Language::Python,
                "a\n",
                "a\nis_admin()\n",
                "a\nb\nis_admin()\n",
            ),
            (
                "an `else` below",
                Language::Python,
                "if a:\n    b\nelse:\n    c\n",
                "if a:\n    x\nelse:\n    c\n",
                "if a:\n    x\n    y\nelse:\n    c\n",
            ),
            (
                "a function after the last line of another",
                Language::Python,
                "def q():\n    x = 1\n\n\nz()\n",
                "def a():\n    x = 2\n\n\nz()\n",
                "def a():\n    x = 2\n\n\ndef b():\n    x = 3\n\n\nz()\n",
            ),
            (
                "a line in the same block",
                Language::Python,
                "def q():\n    x = 1\n    return x\n",
                "def a():\n    x = 2\n    return x\n",
                "def a():\n    x = 2\n    y = 3\n    return x\n",
            ),
            (
                "rows below",
                Language::Python,
                "[\n    a,\n    (1, 2),\n]\n",
                "[\n    x,\n    (1, 2),\n]\n",
                "[\n    x,\n    y,\n    (1, 2),\n]\n",
            ),
            (
                "under a comment",
                Language::TypeScript,
                "/** One. */\na;\n",
                "/** One. */\nx;\n",
                "/** One. */\ny;\nx;\n",
            ),
        ] {
            let got = ask_in(lang, base, small, large);
            assert_eq!(got.as_deref(), Some(large), "{name}");
        }
    }

    #[test]
    fn a_large_deletion_on_both_sides() {
        let gone: String = (0..3000).map(|i| format!("gone({i});\n")).collect();
        let base = format!("a;\n{gone}b;\nc;\n");
        let (small, large) = ("a;\nb;\nx;\n", "a;\nb;\nx;\ny;\n");
        assert_eq!(ask(&base, small, large).as_deref(), Some(large));
        // One of the lines is still further down: moved, not deleted.
        let moved = format!("{large}gone(2999);\n");
        assert_eq!(ask(&base, small, &moved), None);
    }

    #[test]
    fn a_longer_insert_in_a_function_is_declined() {
        let f = |body: &str| format!("function f() {{\n  a();\n{body}  z();\n}}\n");
        let c = |body: &str| format!("class C {{\n  a = 1;\n{body}  z = 2;\n}}\n");
        let x = "  b();\n";
        assert_eq!(ask(&f(""), &f(x), &f("  b();\n  c();\n")), None);
        let large = c("  b = 3;\n  c = 4;\n");
        assert_eq!(ask(&c(""), &c("  b = 3;\n"), &large), Some(large));
        // Replaced lines are not an insertion.
        let large = f("  b();\n  c();\n");
        assert_eq!(ask(&f("  q();\n"), &f(x), &large), Some(large));
    }

    #[test]
    fn odd_texts_do_not_panic() {
        for (name, base, small, large, want) in [
            ("an emptied side", "a\nb\n", "", "a\nx\n", false),
            ("no final newline", "a\nb", "a\nx", "a\nx\ny", false),
            ("one final newline", "a\nb\n", "a\nx\n", "a\ny\nx", false),
            (
                "CRLF on one side",
                "a\nb\n",
                "a\r\nx\r\n",
                "a\nx\ny\n",
                false,
            ),
            (
                "CRLF everywhere",
                "a\r\nb\r\n",
                "a\r\nx\r\n",
                "a\r\nx\r\ny\r\n",
                true,
            ),
            (
                "only blank lines",
                "a\nb\n",
                "a\n\nb\n",
                "a\n\n\nx\nb\n",
                false,
            ),
            ("not ASCII", "a\n", "a\né\n", "a\né\n\u{a0}ü\n", true),
        ] {
            let want = want.then_some(large);
            assert_eq!(ask(base, small, large).as_deref(), want, "{name}");
        }
    }
}
