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
    let (small, large) = if holds(&base_lines, &ours, &theirs) {
        (ours, theirs)
    } else if holds(&base_lines, &theirs, &ours) {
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

    /// How many lines are `code`, whatever their indentation.
    fn count(&self, code: &str) -> usize {
        self.lines.iter().filter(|l| l.trim() == code).count()
    }
}

/// Whether every change of `small` is in `large`: a change of exactly the same
/// base lines (an overlapping or wider one is a different edit) whose new
/// lines hold the smaller change's.
fn holds(base: &[&str], small: &Side, large: &Side) -> bool {
    !small.hunks.is_empty()
        && small.hunks.iter().all(|(at, new)| {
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
            // A line the smaller side removed and the larger one kept, moved
            // or indented is a change the larger side doesn't have. Also when
            // both removed it here: the larger may have it further down.
            contains(base.get(..at.start).unwrap_or_default(), s, l)
                && removed
                    .iter()
                    .filter_map(|r| code_line(r))
                    .all(|r| large.count(r) <= small.count(r))
        })
}

/// Whether the new lines `l` are the new lines `s` with only whole pieces of
/// code before and after them, so that `s` means the same in both. `above`
/// are the lines of base before the change.
fn contains(above: &[&str], s: &[&str], l: &[&str]) -> bool {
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
    let filled = |x: &&&str| !x.trim().is_empty();
    let first = s.iter().find(filled).copied().unwrap_or_default();
    if pre.iter().any(|x| !x.trim().is_empty()) {
        // Python has no brackets to count: `class B:` before the same method
        // is only seen by its smaller indentation.
        let outdented = |x: &&str| !x.trim().is_empty() && indent(x) < indent(first);
        if ends_open(pre) || binds_previous(first) || pre.iter().any(outdented) {
            return false;
        }
        // A decorator or `if (x)` of base right above the change now belongs
        // to the larger side's extra lines.
        if waits_for_code(above) {
            return false;
        }
    }
    // Both added `@cached` above `f`, and the larger side also a new `g`
    // between them: the decorator is now on `g`.
    !(post.iter().any(|x| !x.trim().is_empty()) && ends_open(s))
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
        || line.ends_with([
            ':', '(', '[', '{', '=', '+', '-', '*', '/', '&', '|', '?', '.', '\\', '<',
        ])
        || line.ends_with("=>")
}

/// Whether a line may belong to the code before it: a further branch of a
/// statement, which an `if` or `try` put before it would take over, or a
/// further call of a chain (but not `...rest`).
fn binds_previous(line: &str) -> bool {
    let line = line.trim_start();
    let chained = line.starts_with("?.") || (line.starts_with('.') && !line.starts_with(".."));
    chained
        || matches!(
            first_word(line),
            "else" | "elif" | "except" | "catch" | "finally"
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::DiffAlgorithm;

    /// The rule's own answer, the same in both side orders and with both
    /// diffs. Asked directly: in a whole merge another rule or check could
    /// hide a missing guard.
    fn ask(base: &str, small: &str, large: &str) -> Option<String> {
        let mut answers = Vec::new();
        for diff_algorithm in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
            let opts = line::MergeOptions {
                diff_algorithm,
                ..Default::default()
            };
            for texts in [[base, small, large], [base, large, small]] {
                answers.push(merge(texts, &opts, Language::TypeScript));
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
