//! Codex `apply_patch` for the drift radar hook (`dupes_hook`): the files a
//! patch writes and their text after it, so their functions can be
//! fingerprinted before the edit lands.
//!
//! Codex's `PreToolUse` payload for `apply_patch` holds the patch in
//! `tool_input.command` (https://developers.openai.com/codex/hooks). The
//! grammar is Codex's (codex-rs/apply-patch/src/parser.rs):
//!
//! ```text
//! *** Begin Patch
//! *** Add File: path        then `+` lines: the new file
//! *** Delete File: path
//! *** Update File: path
//! *** Move to: new/path     (optional)
//! @@ optional context line  then ` ` context, `-` removed, `+` added lines
//! *** End of File           (optional)
//! *** End Patch
//! ```
//!
//! Hunks are applied the way Codex applies them: in order, each one searched
//! from where the last one ended (or at the end of the file, when it is marked
//! `*** End of File`), matched exactly, then ignoring trailing whitespace, then
//! ignoring surrounding whitespace, then also reading Unicode dashes, quotes
//! and spaces as their ASCII forms. A hunk matched that last way keeps the
//! file's own text for its context lines. A hunk that matches in none of these
//! ways and whose last old line is empty is searched once more without that
//! line. A hunk that still matches nothing makes the whole file unknown
//! (`None`): the hook says nothing about a patch Codex itself would reject.

/// One file a patch writes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PatchedFile {
    /// Where the file is after the patch (the `Move to:` path when moved).
    pub path: String,
    /// The path it had before, when the patch moves it.
    pub moved_from: Option<String>,
    pub op: Op,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Op {
    /// A new file with this text.
    Add(String),
    /// Hunks to apply to the existing file.
    Update(Vec<Hunk>),
}

/// One `@@` chunk of an update.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub(crate) struct Hunk {
    /// The text after `@@ `, a line to find first, when there is one.
    pub anchor: Option<String>,
    /// Context and removed lines: what the hunk replaces.
    pub old: Vec<String>,
    /// Context and added lines: what it puts there.
    pub new: Vec<String>,
    /// Where each context line is in `old` and in `new`.
    pub context: Vec<(usize, usize)>,
    /// `*** End of File` follows: `old` is the end of the file.
    pub eof: bool,
}

const ADD: &str = "*** Add File: ";
const DELETE: &str = "*** Delete File: ";
const UPDATE: &str = "*** Update File: ";
const MOVE: &str = "*** Move to: ";
const END_OF_FILE: &str = "*** End of File";
/// The first lines Codex accepts around a patch wrapped in a heredoc.
const HEREDOC: [&str; 3] = ["<<EOF", "<<'EOF'", "<<\"EOF\""];

/// The files `patch` adds or updates, in patch order (deleted files are left
/// out: they hold no new function). `None` when it is not a patch.
pub(crate) fn parse(patch: &str) -> Option<Vec<PatchedFile>> {
    let all: Vec<&str> = patch
        .trim()
        .lines()
        .map(|l| l.trim_end_matches('\r'))
        .collect();
    let mut lines = body(&all)?.iter().copied().peekable();
    let mut out: Vec<PatchedFile> = Vec::new();
    while let Some(line) = lines.next() {
        let head = line.trim();
        if let Some(path) = head.strip_prefix(ADD) {
            let mut text = String::new();
            while let Some(l) = lines.next_if(|l| l.starts_with('+')) {
                text.push_str(&l[1..]);
                text.push('\n');
            }
            out.push(PatchedFile {
                path: path.trim().to_owned(),
                moved_from: None,
                op: Op::Add(text),
            });
        } else if head.starts_with(DELETE) {
            continue;
        } else if let Some(path) = head.strip_prefix(UPDATE) {
            let path = path.trim().to_owned();
            let mut moved_to = None;
            if let Some(l) = lines.next_if(|l| l.trim_end().starts_with(MOVE)) {
                moved_to = Some(l[MOVE.len()..].trim().to_owned());
            }
            let mut hunks: Vec<Hunk> = Vec::new();
            // Markers start their line: an indented one is a context line.
            while let Some(l) =
                lines.next_if(|l| !l.trim_end().starts_with("*** ") || l.trim_end() == END_OF_FILE)
            {
                if let Some(rest) = l.strip_prefix("@@") {
                    // Only one space is syntax: the rest is the anchor's indentation.
                    let anchor = match rest.trim_end() {
                        "" => None,
                        a => Some(a.strip_prefix(' ')?.to_owned()),
                    };
                    hunks.push(Hunk {
                        anchor,
                        ..Hunk::default()
                    });
                    continue;
                }
                if hunks.last().is_some_and(|h| h.eof) {
                    // Nothing but blank lines and a new `@@` may follow the marker.
                    if l.trim().is_empty() {
                        continue;
                    }
                    return None;
                }
                if l.trim_end() == END_OF_FILE {
                    let h = hunks.last_mut()?;
                    if h.old.is_empty() && h.new.is_empty() {
                        return None;
                    }
                    h.eof = true;
                    continue;
                }
                // The first hunk of a file may omit its `@@` line.
                if hunks.is_empty() {
                    hunks.push(Hunk::default());
                }
                let h = hunks.last_mut()?;
                match l.chars().next() {
                    Some('+') => h.new.push(l[1..].to_owned()),
                    Some('-') => h.old.push(l[1..].to_owned()),
                    Some(' ') => {
                        h.context.push((h.old.len(), h.new.len()));
                        h.old.push(l[1..].to_owned());
                        h.new.push(l[1..].to_owned());
                    }
                    // Codex reads a blank line in a hunk as an empty context line.
                    None => {
                        h.context.push((h.old.len(), h.new.len()));
                        h.old.push(String::new());
                        h.new.push(String::new());
                    }
                    Some(_) => return None,
                }
            }
            if hunks.is_empty() {
                return None;
            }
            let (path, moved_from) = match moved_to {
                Some(to) => (to, Some(path)),
                None => (path, None),
            };
            out.push(PatchedFile {
                path,
                moved_from,
                op: Op::Update(hunks),
            });
        } else if head.is_empty() {
            continue;
        } else {
            return None;
        }
    }
    out.iter().all(|f| !f.path.is_empty()).then_some(out)
}

/// The lines between the envelope lines. Codex accepts whitespace around those.
/// The end marker is the last line: an earlier one is a context line, or an error.
fn between_markers<'a, 'p>(lines: &'a [&'p str]) -> Option<&'a [&'p str]> {
    match lines {
        [first, body @ .., last]
            if first.trim() == "*** Begin Patch" && last.trim() == "*** End Patch" =>
        {
            Some(body)
        }
        _ => None,
    }
}

/// The patch's body: bare, or else unwrapped once from a heredoc. Like Codex,
/// this takes only the exact opening lines, but any last line that ends in `EOF`.
fn body<'a, 'p>(lines: &'a [&'p str]) -> Option<&'a [&'p str]> {
    between_markers(lines).or_else(|| match lines {
        [first, inner @ .., last] if HEREDOC.contains(first) && last.ends_with("EOF") => {
            between_markers(inner)
        }
        _ => None,
    })
}

/// A located hunk: `new` replaces the `old_len` lines at `start`.
struct Edit<'h> {
    start: usize,
    old_len: usize,
    new: &'h [String],
    /// The context lines that keep the file's text: none unless the match was
    /// loose. May still hold pairs for a trailing blank line that was dropped.
    context: &'h [(usize, usize)],
}

/// `text` with `hunks` applied, or `None` when one does not match. The result
/// has LF line ends and a final newline whatever `text` has: it is only
/// fingerprinted, never written.
pub(crate) fn apply(text: &str, hunks: &[Hunk]) -> Option<String> {
    let lines: Vec<&str> = text.lines().collect();
    // Hunks match the original lines only, never what an earlier hunk added.
    let mut edits: Vec<Edit> = Vec::with_capacity(hunks.len());
    let mut at = 0;
    for h in hunks {
        if let Some(anchor) = &h.anchor {
            at = find(&lines, std::slice::from_ref(anchor), at)?.0 + 1;
        }
        if h.old.is_empty() {
            // A hunk that only adds lines appends them (Codex does the same),
            // and the next hunk is still searched from here.
            edits.push(Edit {
                start: lines.len(),
                old_len: 0,
                new: &h.new,
                context: &[],
            });
            continue;
        }
        let (mut old, mut new) = (h.old.as_slice(), h.new.as_slice());
        let mut found = seek(&lines, old, at, h.eof);
        if found.is_none() {
            // Codex's one retry: the blank line may only stand for the file's
            // final newline, or separate this hunk from the next.
            old = without_trailing_blank(old)?;
            new = without_trailing_blank(new).unwrap_or(new);
            found = seek(&lines, old, at, h.eof);
        }
        let (start, loose) = found?;
        edits.push(Edit {
            start,
            old_len: old.len(),
            new,
            context: if loose { &h.context } else { &[] },
        });
        at = start + old.len();
    }
    // Stable: appended hunks go last, in patch order.
    edits.sort_by_key(|e| e.start);
    let mut out: Vec<&str> = Vec::with_capacity(lines.len());
    let mut done = 0;
    for e in edits {
        out.extend(&lines[done..e.start]);
        let base = out.len();
        out.extend(e.new.iter().map(String::as_str));
        for &(old, new) in e.context {
            if old >= e.old_len || new >= e.new.len() {
                break; // The dropped blank line: pairs are in line order.
            }
            out[base + new] = lines[e.start + old];
        }
        done = e.start + e.old_len;
    }
    out.extend(&lines[done..]);
    let mut text = out.join("\n");
    if !out.is_empty() {
        text.push('\n');
    }
    Some(text)
}

/// `lines` without its last line, when that line is exactly empty.
fn without_trailing_blank(lines: &[String]) -> Option<&[String]> {
    match lines {
        [rest @ .., last] if last.is_empty() => Some(rest),
        _ => None,
    }
}

/// Where a hunk's old lines are, at or after `at`, or only at the end of the
/// file with `eof`. No lines at all match right at `at`, even with `eof`: Codex
/// inserts there. The flag is `find`'s.
fn seek(lines: &[&str], want: &[String], at: usize, eof: bool) -> Option<(usize, bool)> {
    if want.is_empty() {
        return Some((at, false));
    }
    let from = if eof {
        at.max(lines.len().saturating_sub(want.len()))
    } else {
        at
    };
    find(lines, want, from)
}

/// Where `want` first occurs in `lines` at or after `from`: exact, then
/// ignoring trailing whitespace, then ignoring surrounding whitespace, then
/// also comparing characters by their `ascii` form. The flag is true for that
/// last, loose match. A stricter match anywhere wins over an earlier looser one.
fn find(lines: &[&str], want: &[String], from: usize) -> Option<(usize, bool)> {
    type LineEq = fn(&str, &str) -> bool;
    let tries: [(LineEq, bool); 4] = [
        (|a, b| a == b, false),
        (|a, b| a.trim_end() == b.trim_end(), false),
        (|a, b| a.trim() == b.trim(), false),
        (
            |a, b| a.trim().chars().map(ascii).eq(b.trim().chars().map(ascii)),
            true,
        ),
    ];
    if want.len() > lines.len() {
        return None;
    }
    let last = lines.len() - want.len();
    for (eq, loose) in tries {
        if let Some(i) = (from..=last).find(|&i| {
            lines[i..i + want.len()]
                .iter()
                .zip(want)
                .all(|(a, b)| eq(a, b))
        }) {
            return Some((i, loose));
        }
    }
    None
}

/// The ASCII character Codex reads `c` as when it locates a hunk (`normalise`
/// in codex-rs/apply-patch/src/seek_sequence.rs). Exactly its table: a wider
/// one would accept patches Codex rejects.
fn ascii(c: char) -> char {
    match c {
        '\u{2010}'..='\u{2015}' | '\u{2212}' => '-',
        '\u{2018}'..='\u{201B}' => '\'',
        '\u{201C}'..='\u{201F}' => '"',
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => ' ',
        other => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(v: &[&str]) -> Vec<String> {
        v.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_add_update_move_and_delete() {
        let patch = "*** Begin Patch\n\
                     *** Add File: src/new.ts\n\
                     +export const a = 1;\n\
                     +\n\
                     *** Delete File: old.ts\n\
                     *** Update File: src/x.py\n\
                     *** Move to: src/y.py\n\
                     @@ def f():\n\
                     \x20    a = 1\n\
                     -    return a\n\
                     +    return a + 1\n\
                     @@\n\
                     +def g():\n\
                     +    pass\n\
                     *** End of File\n\
                     *** End Patch\n";
        let files = parse(patch).unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "src/new.ts");
        assert_eq!(files[0].op, Op::Add("export const a = 1;\n\n".into()));
        assert_eq!(files[1].path, "src/y.py");
        assert_eq!(files[1].moved_from.as_deref(), Some("src/x.py"));
        let Op::Update(h) = &files[1].op else {
            panic!("update")
        };
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].anchor.as_deref(), Some("def f():"));
        assert_eq!(h[0].old, s(&["    a = 1", "    return a"]));
        assert_eq!(h[0].new, s(&["    a = 1", "    return a + 1"]));
        assert_eq!(h[1].anchor, None);
        assert!(h[1].old.is_empty());
    }

    #[test]
    fn rejects_what_is_not_a_patch() {
        for bad in [
            "",
            "hello",
            "*** Begin Patch\n*** Add File: a.ts\n+x\n",
            "*** Begin Patch\n*** Frobnicate: a.ts\n*** End Patch\n",
            "*** Begin Patch\n*** Update File: a.ts\n*** End Patch\n",
            "*** Begin Patch\n*** Update File: a.ts\n@@\n?bad\n*** End Patch\n",
            "*** Begin Patch\n*** Add File: \n+x\n*** End Patch\n",
        ] {
            assert_eq!(parse(bad), None, "{bad:?}");
        }
        assert_eq!(
            parse("  *** Begin Patch\n*** Delete File: a.ts\n*** End Patch"),
            Some(vec![])
        );
    }

    #[test]
    fn applies_hunks_like_codex() {
        let text = "def f():\n    a = 1\n    return a\n\ndef h():\n    return 2\n";
        let hunk = |anchor: Option<&str>, old: &[&str], new: &[&str]| Hunk {
            anchor: anchor.map(str::to_owned),
            old: s(old),
            new: s(new),
            ..Hunk::default()
        };
        let cases: Vec<(Vec<Hunk>, Option<&str>)> = vec![
            (
                vec![hunk(None, &["    return a"], &["    return a + 1"])],
                Some("def f():\n    a = 1\n    return a + 1\n\ndef h():\n    return 2\n"),
            ),
            // Trailing whitespace in the hunk still matches.
            (
                vec![hunk(Some("def h():"), &["    return 2  "], &["    return 3"])],
                Some("def f():\n    a = 1\n    return a\n\ndef h():\n    return 3\n"),
            ),
            // Pure addition: appended.
            (
                vec![hunk(None, &[], &["", "def g():", "    pass"])],
                Some("def f():\n    a = 1\n    return a\n\ndef h():\n    return 2\n\ndef g():\n    pass\n"),
            ),
            // Hunks apply in order: the second is searched after the first.
            (
                vec![
                    hunk(Some("def h():"), &["    return 2"], &["    return 9"]),
                    hunk(None, &["    a = 1"], &["    a = 2"]),
                ],
                None,
            ),
            (vec![hunk(None, &["nope"], &["x"])], None),
            (vec![hunk(Some("def zzz():"), &["x"], &["y"])], None),
        ];
        for (hunks, want) in cases {
            assert_eq!(apply(text, &hunks).as_deref(), want, "{hunks:?}");
        }
    }

    /// Patches the hook used to misread, each with the text Codex writes.
    #[test]
    fn reads_and_applies_the_awkward_patches() {
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            (
                "the end of file marker picks the last copy",
                "a\nb\na\n",
                "@@\n-a\n+x\n*** End of File\n",
                Some("a\nb\nx\n"),
            ),
            (
                "blank lines after the marker are not context",
                "a\nb\n",
                "@@\n-b\n+x\n*** End of File\n\n",
                Some("a\nx\n"),
            ),
            (
                "a hunk after the marker needs its @@ line",
                "a\nb\n",
                "@@\n-b\n+x\n*** End of File\n+y\n",
                None,
            ),
            (
                "the marker needs a hunk before it",
                "a\n",
                "@@\n*** End of File\n",
                None,
            ),
            (
                "a block that is not at the end of the file",
                "a\nb\n",
                "@@\n-a\n+x\n*** End of File\n",
                None,
            ),
            (
                "an anchor keeps its indentation",
                "    return a\nz\nreturn a\nz\n",
                "@@     return a\n-z\n+y\n",
                Some("    return a\ny\nreturn a\nz\n"),
            ),
            (
                "an indented anchor skips an unindented copy",
                "return a\nz\n    return a\nz\n",
                "@@     return a\n-z\n+y\n",
                Some("return a\nz\n    return a\ny\n"),
            ),
            ("@@ needs a space", "a\n", "@@a\n+x\n", None),
            (
                "context that looks like a marker",
                "*** note\n*** End Patch\n*** End of File\na\n",
                "@@\n *** note\n *** End Patch\n *** End of File\n-a\n+x\n",
                Some("*** note\n*** End Patch\n*** End of File\nx\n"),
            ),
            (
                "an end marker before the end",
                "a\n",
                "@@\n-a\n+x\n*** End Patch\n",
                None,
            ),
            (
                "an append before another hunk",
                "a\nb\n",
                "@@\n+z\n@@\n-a\n+x\n",
                Some("x\nb\nz\n"),
            ),
            (
                "a hunk does not match an added line",
                "a\n",
                "@@\n-a\n+x\n+y\n@@\n-y\n+z\n",
                None,
            ),
            ("every line deleted", "a\n", "@@\n-a\n", Some("")),
        ];
        for (what, old, body, want) in cases {
            let patch = format!("*** Begin Patch\n*** Update File: a.py\n{body}*** End Patch\n");
            let got = parse(&patch).and_then(|files| match &files[0].op {
                Op::Update(hunks) => apply(old, hunks),
                Op::Add(_) => panic!("{what}: update"),
            });
            assert_eq!(got.as_deref(), *want, "{what}");
        }
    }

    /// `old` after an update with the hunks in `body`.
    fn updated(old: &str, body: &str) -> Option<String> {
        let patch = format!("*** Begin Patch\n*** Update File: a.py\n{body}*** End Patch\n");
        match &parse(&patch).expect("a patch")[0].op {
            Op::Update(hunks) => apply(old, hunks),
            Op::Add(_) => panic!("update"),
        }
    }

    #[test]
    fn each_unicode_dash_quote_and_space_matches_its_ascii_form() {
        let table = [
            (
                '-',
                "\u{2010}\u{2011}\u{2012}\u{2013}\u{2014}\u{2015}\u{2212}",
            ),
            ('\'', "\u{2018}\u{2019}\u{201A}\u{201B}"),
            ('"', "\u{201C}\u{201D}\u{201E}\u{201F}"),
            (
                ' ',
                "\u{00A0}\u{2002}\u{2003}\u{2004}\u{2005}\u{2006}\u{2007}\u{2008}\u{2009}\u{200A}\
                 \u{202F}\u{205F}\u{3000}",
            ),
        ];
        for (plain, forms) in table {
            for c in forms.chars() {
                for (file, patch) in [(c, plain), (plain, c)] {
                    assert_eq!(
                        updated(&format!("a{file}b\nz\n"), &format!("@@\n-a{patch}b\n+x\n")),
                        Some("x\nz\n".to_owned()),
                        "{file:?} in the file, {patch:?} in the patch"
                    );
                }
            }
        }
    }

    #[test]
    fn matches_unicode_loosely_and_last() {
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            // Accepted.
            (
                "a loose anchor",
                "b\n# a \u{2014} z\nb\n",
                "@@ # a - z\n-b\n+x\n",
                Some("b\n# a \u{2014} z\nx\n"),
            ),
            (
                "another indentation too",
                "    a\u{2013}b\n",
                "@@\n-a-b  \n+x\n",
                Some("x\n"),
            ),
            (
                "at the end of the file",
                "a\u{2013}b\nz\na\u{2013}b\n",
                "@@\n-a-b\n+x\n*** End of File\n",
                Some("a\u{2013}b\nz\nx\n"),
            ),
            // Context keeps the file's text.
            (
                "context keeps its quotes",
                "s = \u{201C}x\u{201D}\nb\n",
                "@@\n s = \"x\"\n-b\n+y\n",
                Some("s = \u{201C}x\u{201D}\ny\n"),
            ),
            (
                "context after added and removed lines",
                "p\nq\n\ns = \u{2018}x\u{2019}\nb\n",
                "@@\n+n\n-p\n-q\n\n+m\n s = 'x'\n-b\n+y\n",
                Some("n\n\nm\ns = \u{2018}x\u{2019}\ny\n"),
            ),
            (
                "whitespace-only differences still take the patch's text",
                "a  \nb\n",
                "@@\n a\n-b\n+y\n",
                Some("a\ny\n"),
            ),
            (
                "loose context keeps the file's indentation too",
                "  s = \u{201C}x\u{201D}\n    k\nb\n",
                "@@\n s = \"x\"\n k\n-b\n+y\n",
                Some("  s = \u{201C}x\u{201D}\n    k\ny\n"),
            ),
            (
                "a loose hunk is searched from after the hunk before it",
                "a\nx\u{2013}y\nb\nx\u{2013}y\n",
                "@@\n-b\n+c\n@@\n-x-y\n+z\n",
                Some("a\nx\u{2013}y\nc\nz\n"),
            ),
            // Near misses.
            (
                "a loose match only before the hunk before it",
                "x\u{2013}y\nb\n",
                "@@\n-b\n+c\n@@\n-x-y\n+z\n",
                None,
            ),
            (
                "em dash, two hyphens",
                "a\u{2014}b\n",
                "@@\n-a--b\n+x\n",
                None,
            ),
            ("ellipsis", "a\u{2026}b\n", "@@\n-a...b\n+x\n", None),
            ("prime", "a\u{2032}b\n", "@@\n-a'b\n+x\n", None),
            ("guillemet", "a\u{00AB}b\n", "@@\n-a\"b\n+x\n", None),
            ("soft hyphen", "a\u{00AD}b\n", "@@\n-a-b\n+x\n", None),
            ("zero width space", "a\u{200B}b\n", "@@\n-a b\n+x\n", None),
            ("em quad", "a\u{2001}b\n", "@@\n-a b\n+x\n", None),
            (
                "double quotes, single quotes",
                "\u{201C}a\u{201D}\n",
                "@@\n-'a'\n+x\n",
                None,
            ),
            (
                "one loose line, one absent",
                "a\u{2013}b\nc\n",
                "@@\n a-b\n-d\n+x\n",
                None,
            ),
            (
                "an anchor that is a near miss",
                "a\u{2014}z\nb\n",
                "@@ a--z\n-b\n+x\n",
                None,
            ),
            // A stricter match wins over an earlier loose one.
            (
                "exact",
                "a\u{2013}b\na-b\n",
                "@@\n-a-b\n+x\n",
                Some("a\u{2013}b\nx\n"),
            ),
            (
                "exact, Unicode in the patch",
                "a-b\na\u{2013}b\n",
                "@@\n-a\u{2013}b\n+x\n",
                Some("a-b\nx\n"),
            ),
            (
                "but for trailing whitespace",
                "a\u{2013}b\na-b  \n",
                "@@\n-a-b\n+x\n",
                Some("a\u{2013}b\nx\n"),
            ),
            (
                "but for surrounding whitespace",
                "a\u{2013}b\n  a-b\n",
                "@@\n-a-b\n+x\n",
                Some("a\u{2013}b\nx\n"),
            ),
            (
                "exact anchor",
                "a\u{2013}b\nz\na-b\nz\n",
                "@@ a-b\n-z\n+x\n",
                Some("a\u{2013}b\nz\na-b\nx\n"),
            ),
        ];
        for (what, old, body, want) in cases {
            assert_eq!(updated(old, body).as_deref(), *want, "{what}");
        }
    }

    /// Codex searches once more without a hunk's trailing blank line, but only
    /// when the whole hunk matches nothing.
    #[test]
    fn retries_without_the_trailing_blank_line() {
        let cases: &[(&str, &str, &str, Option<&str>)] = &[
            ("end of file", "a\n", "@@\n-a\n+x\n\n", Some("x\n")),
            ("mid-file", "b\nc\n", "@@\n-b\n+x\n\n", Some("x\nc\n")),
            (
                "with the end of file marker",
                "a\nb\na\n",
                "@@\n-a\n+x\n\n*** End of File\n",
                Some("a\nb\nx\n"),
            ),
            (
                "new lines that do not end blank stay whole",
                "a\n",
                "@@\n a\n\n+x\n",
                Some("a\n\nx\n"),
            ),
            (
                "the next hunk starts right after the trimmed one",
                "a\nb\n",
                "@@\n-a\n+x\n\n@@\n-b\n+y\n",
                Some("x\ny\n"),
            ),
            (
                "only a blank line: insert at the cursor",
                "a\nb\n",
                "@@ a\n\n+x\n",
                Some("a\n\nx\nb\n"),
            ),
            (
                "only a blank line, with the marker",
                "a\nb\n",
                "@@ a\n\n+x\n*** End of File\n",
                Some("a\n\nx\nb\n"),
            ),
            ("empty file", "", "@@\n-\n+x\n", Some("x\n")),
            (
                "loose match, context dropped from old only",
                "a\u{2013}b\n",
                "@@\n a-b\n\n+x\n",
                Some("a\u{2013}b\n\nx\n"),
            ),
            (
                "loose match, context dropped from new only",
                "a\u{2013}b\n\n",
                "@@\n a-b\n\n-\n",
                Some("a\u{2013}b\n"),
            ),
            // The full hunk wins over the retry, wherever and however it matches.
            (
                "a later exact match beats an earlier retry",
                "a\nz\na\n\n",
                "@@\n-a\n+x\n\n",
                Some("a\nz\nx\n\n"),
            ),
            (
                "a later loose full match beats an exact retry",
                "a-b\nz\na\u{2013}b\n\n",
                "@@\n-a-b\n\n+x\n",
                Some("a-b\nz\n\nx\n"),
            ),
            // Near misses Codex refuses.
            ("two trailing blank lines", "a\n", "@@\n-a\n+x\n\n\n", None),
            (
                "the last line is a space, not empty",
                "a\n",
                "@@\n-a\n+x\n  \n",
                None,
            ),
            ("the blank line comes first", "a\n", "@@\n\n-a\n+x\n", None),
            ("only the new lines end blank", "a\n", "@@\n-b\n+\n", None),
            ("another line is absent", "a\n", "@@\n a\n-b\n+x\n\n", None),
            (
                "the marker, but not at the end",
                "a\nb\n",
                "@@\n-a\n+x\n\n*** End of File\n",
                None,
            ),
            (
                "the only match is before the previous hunk",
                "a\nb\n",
                "@@\n-b\n+c\n@@\n-a\n+x\n\n",
                None,
            ),
        ];
        for (name, old, body, want) in cases {
            assert_eq!(updated(old, body).as_deref(), *want, "{name}");
        }
    }

    const BARE: &str = "*** Begin Patch\n*** Add File: a.ts\n+x\n*** End Patch";

    #[test]
    fn reads_a_patch_in_a_heredoc() {
        let want = parse(BARE);
        assert!(want.is_some());
        for wrapped in [
            format!("<<EOF\n{BARE}\nEOF\n"),
            format!("<<'EOF'\n{BARE}\nEOF\n"),
            format!("<<\"EOF\"\n{BARE}\nEOF\n"),
            format!("<<'EOF'\n{BARE}\nEOF"),
            format!("\n  <<'EOF'\n{BARE}\nEOF  \n\n"),
            format!("<<'EOF'\n{BARE}\nEOF\n").replace('\n', "\r\n"),
            format!("<<'EOF'\n{BARE}\n  EOF\n"),
        ] {
            assert_eq!(parse(&wrapped), want, "{wrapped:?}");
        }

        let update = "<<'EOF'\n*** Begin Patch\n*** Update File: a.py\n\
                      @@\n a\n-b\n+x\n*** End Patch\nEOF\n";
        let files = parse(update).unwrap();
        let Op::Update(hunks) = &files[0].op else {
            panic!("update")
        };
        assert_eq!(apply("a\nb\nc\n", hunks).as_deref(), Some("a\nx\nc\n"));
    }

    /// Codex rejects each of these, so the hook must stay silent.
    #[test]
    fn refuses_what_is_not_quite_a_heredoc() {
        for bad in [
            // The opening line.
            format!("<<\"EOF'\n{BARE}\nEOF\n"),
            format!("<<'PATCH'\n{BARE}\nPATCH\n"),
            format!("<<-EOF\n{BARE}\nEOF\n"),
            format!("<< 'EOF'\n{BARE}\nEOF\n"),
            format!("<<'EOF' \n{BARE}\nEOF\n"),
            format!("apply_patch <<'EOF'\n{BARE}\nEOF\n"),
            format!("{BARE}\nEOF\n"),
            // The closing line.
            format!("<<'EOF'\n{BARE}\n"),
            format!("<<'EOF'\n{BARE}\nEOF x\n"),
            format!("<<'EOF'\n{BARE}\nEOF\necho done\n"),
            format!("<<'EOF'\n{BARE}EOF\n"),
            // What is inside.
            "<<'EOF'\n*** Begin Patch\n*** Add File: a.ts\n+x\nEOF\n".to_owned(),
            "<<'EOF'\n*** Add File: a.ts\n+x\n*** End Patch\nEOF\n".to_owned(),
            format!("<<'EOF'\n\n{BARE}\nEOF\n"),
            format!("<<'EOF'\n<<'EOF'\n{BARE}\nEOF\nEOF\n"),
            // Too short.
            "<<EOF".to_owned(),
            "<<EOF\nEOF".to_owned(),
            "<<EOF\n*** Begin Patch\nEOF".to_owned(),
        ] {
            assert_eq!(parse(&bad), None, "{bad:?}");
        }
    }

    #[test]
    fn a_bare_patch_wins_over_a_heredoc() {
        let bare = "*** Begin Patch\n*** Add File: run.sh\n\
                    +cat <<'EOF'\n+hi\n+EOF\n*** End Patch\n";
        let want = Some(vec![PatchedFile {
            path: "run.sh".into(),
            moved_from: None,
            op: Op::Add("cat <<'EOF'\nhi\nEOF\n".into()),
        }]);
        assert_eq!(parse(bare), want);
        assert_eq!(parse(&format!("<<'EOF'\n{bare}EOF\n")), want);
    }
}

#[cfg(test)]
mod property {
    //! Check `parse` and `apply` against edit scripts rendered as patches.
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    const PATH: &str = "src/é x.py";
    const ABSENT: &str = "<absent>";

    // ---- Generator ------------------------------------------------------

    /// Few enough lines that blocks repeat; some look like patch syntax. None
    /// ends in whitespace, which an anchor can't carry.
    const LINES: [&str; 12] = [
        "",
        "return a",
        "    return a",
        "}",
        "  }",
        "é",
        "+x",
        "-x",
        "@@ x",
        "*** note",
        "*** End Patch",
        "*** End of File",
    ];

    type Line = &'static str;

    /// One line of an edit script: ` ` kept, `-` deleted, `+` added.
    type Row = (char, Line);

    #[derive(Debug, Clone)]
    struct Script {
        rows: Vec<Row>,
        crlf_file: bool,
        crlf_patch: bool,
        final_newline: bool,
        radius: usize,
        anchor: bool,
        eof: bool,
        omit_first_header: bool,
        bare_blank: bool,
        append_first: bool,
    }

    fn scripts() -> impl Strategy<Value = Script> {
        let row = (
            prop_oneof![3 => Just(' '), 1 => Just('-'), 1 => Just('+')],
            select(&LINES[..]),
        );
        // A kept copy of the old lines, so that blocks repeat: none, one before
        // the edited lines or one after them.
        let copy = prop_oneof![2 => Just(None), 2 => Just(Some(true)), 1 => Just(Some(false))];
        let radius = prop_oneof![3 => Just(0usize), 1 => 1usize..4];
        let tail = prop::collection::vec(select(&LINES[..]), 0..3);
        (
            (prop::collection::vec(row, 0..14), tail, radius, copy),
            any::<[bool; 8]>(),
        )
            .prop_map(|((mut rows, tail, radius, copy), flags)| {
                if let Some(before) = copy {
                    let kept = side(&rows, '+').into_iter().map(|l| (' ', l));
                    let at = if before { 0 } else { rows.len() };
                    rows.splice(at..at, kept.collect::<Vec<_>>());
                }
                rows.extend(tail.into_iter().map(|l| ('+', l)));
                if rows.iter().all(|r| r.0 == ' ') {
                    rows.push(('+', "return a"));
                }
                let [crlf_file, crlf_patch, final_newline, anchor, eof, omit_first_header, bare_blank, append_first] =
                    flags;
                Script {
                    rows,
                    crlf_file,
                    crlf_patch,
                    final_newline,
                    radius,
                    anchor,
                    eof,
                    omit_first_header,
                    bare_blank,
                    append_first,
                }
            })
    }

    /// The lines of `rows` without those marked `skip`.
    fn side(rows: &[Row], skip: char) -> Vec<Line> {
        let kept = rows.iter().filter(|r| r.0 != skip);
        kept.map(|r| r.1).collect()
    }

    /// A hunk as the patch's author means it.
    #[derive(Debug, Clone)]
    struct Chunk {
        rows: Vec<Row>,
        /// The old line it starts at.
        start: usize,
        anchor: Option<Line>,
        eof: bool,
    }

    /// Whether the first exact match from `cursor` is where `chunk` belongs.
    /// Kept apart from `find`, so the two can't share a bug.
    fn lands(file: &[Line], cursor: usize, chunk: &Chunk) -> bool {
        let old = side(&chunk.rows, '+');
        if old.is_empty() {
            return chunk.start == file.len();
        }
        let mut from = cursor;
        if let Some(anchor) = chunk.anchor {
            match (from..file.len()).find(|&i| file[i] == anchor) {
                Some(i) => from = i + 1,
                None => return false,
            }
        }
        if chunk.eof {
            from = from.max(file.len().saturating_sub(old.len()));
        }
        (from..file.len()).find(|&i| file[i..].starts_with(&old)) == Some(chunk.start)
    }

    impl Script {
        fn old(&self) -> Vec<Line> {
            side(&self.rows, '+')
        }

        fn new_text(&self) -> String {
            let lines = side(&self.rows, '-');
            lines.iter().map(|l| format!("{l}\n")).collect()
        }

        fn old_text(&self) -> String {
            let old = self.old();
            let eol = if self.crlf_file { "\r\n" } else { "\n" };
            let mut text = old.join(eol);
            // A last blank line exists only through its newline.
            if old
                .last()
                .is_some_and(|l| self.final_newline || l.is_empty())
            {
                text.push_str(eol);
            }
            text
        }

        /// The script's hunks, with the least context (from `radius` up) that
        /// puts each one in its place. A hunk of the whole file always lands.
        fn chunks(&self) -> Vec<Chunk> {
            (self.radius..=self.radius + self.rows.len())
                .find_map(|radius| self.chunks_with(radius))
                .expect("a hunk of the whole file lands")
        }

        fn chunks_with(&self, radius: usize) -> Option<Vec<Chunk>> {
            let file = self.old();
            let mut body = self.rows.as_slice();
            let mut out = Vec::new();
            if self.append_first {
                let kept = body.iter().rposition(|r| r.0 != '+').map_or(0, |i| i + 1);
                let (rest, tail) = body.split_at(kept);
                if !tail.is_empty() {
                    body = rest;
                    out.push(Chunk {
                        rows: tail.to_vec(),
                        start: file.len(),
                        anchor: None,
                        eof: self.eof,
                    });
                }
            }
            let mut groups: Vec<(usize, usize)> = Vec::new();
            for i in (0..body.len()).filter(|&i| body[i].0 != ' ') {
                let (lo, hi) = (i.saturating_sub(radius), (i + radius + 1).min(body.len()));
                match groups.last_mut() {
                    Some(g) if lo <= g.1 => g.1 = hi,
                    _ => groups.push((lo, hi)),
                }
            }
            let mut cursor = 0;
            for (lo, hi) in groups {
                let start = side(&body[..lo], '+').len();
                let end = side(&body[..hi], '+').len();
                let plain = Chunk {
                    rows: body[lo..hi].to_vec(),
                    start,
                    anchor: None,
                    eof: self.eof && end == file.len(),
                };
                let anchored = (cursor..start)
                    .rev()
                    .filter(|&i| self.anchor && end > start && !file[i].is_empty())
                    .map(|i| Chunk {
                        anchor: Some(file[i]),
                        ..plain.clone()
                    })
                    .find(|c| lands(&file, cursor, c));
                let chunk = anchored.unwrap_or(plain);
                if !lands(&file, cursor, &chunk) {
                    return None;
                }
                if end > start {
                    cursor = end;
                }
                out.push(chunk);
            }
            Some(out)
        }

        /// `chunks` as a patch; `header` replaces every `@@` line.
        fn render(&self, chunks: &[Chunk], header: Option<&str>) -> String {
            let mut lines = vec![
                "*** Begin Patch".to_owned(),
                format!("*** Update File: {PATH}"),
            ];
            for (i, c) in chunks.iter().enumerate() {
                match (header, c.anchor) {
                    (Some(h), _) => lines.push(h.to_owned()),
                    (None, Some(a)) => lines.push(format!("@@ {a}")),
                    (None, None) if i == 0 && self.omit_first_header => (),
                    (None, None) => lines.push("@@".to_owned()),
                }
                for &(mark, l) in &c.rows {
                    if self.bare_blank && mark == ' ' && l.is_empty() {
                        lines.push(String::new());
                    } else {
                        lines.push(format!("{mark}{l}"));
                    }
                }
                if c.eof {
                    lines.push(END_OF_FILE.to_owned());
                }
            }
            lines.push("*** End Patch\n".to_owned());
            lines.join(if self.crlf_patch { "\r\n" } else { "\n" })
        }
    }

    /// `patch`, which must parse as an update of `PATH` alone, applied to `old`.
    fn patched(patch: &str, old: &str) -> Result<Option<String>, TestCaseError> {
        let files = parse(patch);
        prop_assert!(files.is_some(), "not a patch: {patch:?}");
        let files = files.unwrap_or_default();
        prop_assert_eq!(files.len(), 1);
        prop_assert_eq!(&files[0].path, PATH);
        prop_assert_eq!(&files[0].moved_from, &None);
        match &files[0].op {
            Op::Update(hunks) => Ok(apply(old, hunks)),
            Op::Add(_) => Err(TestCaseError::fail("an update read as an add")),
        }
    }

    /// `chunks` with one context or removed line that is not in the file, or
    /// `None` when they only add lines.
    fn with_absent_line(chunks: &[Chunk], pick: Index) -> Option<Vec<Chunk>> {
        let mut chunks = chunks.to_vec();
        let rows = chunks.iter_mut().flat_map(|c| &mut c.rows);
        let mut old: Vec<&mut Row> = rows.filter(|r| r.0 != '+').collect();
        if old.is_empty() {
            return None;
        }
        let i = pick.index(old.len());
        old[i].1 = ABSENT;
        Some(chunks)
    }

    // ---- Damage ---------------------------------------------------------

    #[derive(Debug, Clone)]
    enum Damage {
        Cut(Index),
        Insert(Index, String),
        DropLine(Index),
        RepeatLine(Index),
    }

    fn garbage() -> impl Strategy<Value = String> {
        let token = select(
            &[
                "é",
                "\r",
                "\n",
                "\r\n",
                "@@",
                "@@ ",
                "*** ",
                " ",
                "+",
                "-",
                "\u{2003}",
                "*** End Patch",
                "*** End of File",
                "*** Move to: ",
                "*** Add File: ",
                "return a",
            ][..],
        );
        let piece = prop_oneof![4 => token.prop_map(str::to_owned), 1 => any::<char>().prop_map(String::from)];
        prop::collection::vec(piece, 0..8).prop_map(|v| v.concat())
    }

    fn damages() -> impl Strategy<Value = Damage> {
        prop_oneof![
            any::<Index>().prop_map(Damage::Cut),
            (any::<Index>(), garbage()).prop_map(|(i, g)| Damage::Insert(i, g)),
            any::<Index>().prop_map(Damage::DropLine),
            any::<Index>().prop_map(Damage::RepeatLine),
        ]
    }

    impl Damage {
        fn to(&self, patch: &str) -> String {
            let char_at = |i: &Index| {
                let ends: Vec<usize> = patch.char_indices().map(|(at, _)| at).collect();
                ends[i.index(ends.len())]
            };
            let mut lines: Vec<&str> = patch.split_inclusive('\n').collect();
            match self {
                Damage::Cut(i) => return patch[..char_at(i)].to_owned(),
                Damage::Insert(i, g) => {
                    let (a, b) = patch.split_at(char_at(i));
                    return format!("{a}{g}{b}");
                }
                Damage::DropLine(i) => {
                    lines.remove(i.index(lines.len()));
                }
                Damage::RepeatLine(i) => {
                    let i = i.index(lines.len());
                    lines.insert(i, lines[i]);
                }
            }
            lines.concat()
        }
    }

    fn is_closed(patch: &str) -> bool {
        let last = patch.trim().lines().last();
        last.is_some_and(|l| l.trim() == "*** End Patch")
    }

    // ---- Properties -----------------------------------------------------

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn apply_gives_the_new_text(script in scripts()) {
            let patch = script.render(&script.chunks(), None);
            let got = patched(&patch, &script.old_text())?;
            prop_assert_eq!(got, Some(script.new_text()), "{}", patch);
        }

        #[test]
        fn a_heredoc_changes_nothing(script in scripts()) {
            let patch = script.render(&script.chunks(), None);
            let bare = parse(&patch);
            prop_assert!(bare.is_some(), "not a patch: {patch:?}");
            prop_assert_eq!(parse(&format!("<<'EOF'\n{patch}EOF\n")), bare, "{}", patch);
        }

        #[test]
        fn absent_context_is_none(script in scripts(), pick in any::<Index>()) {
            let old = script.old_text();
            let chunks = script.chunks();
            if let Some(absent) = with_absent_line(&chunks, pick) {
                let patch = script.render(&absent, None);
                prop_assert_eq!(patched(&patch, &old)?, None, "{}", patch);
            }
            let mut unanchored = chunks.clone();
            let i = pick.index(unanchored.len());
            unanchored[i].anchor = Some(ABSENT);
            let patch = script.render(&unanchored, None);
            prop_assert_eq!(patched(&patch, &old)?, None, "{}", patch);

            // Line numbers are not part of the format: they read as an anchor.
            let numbers = "@@ -9,3 +7,4 @@";
            let patch = script.render(&chunks, Some(numbers));
            prop_assert_eq!(patched(&patch, &old)?, None, "{}", patch);

            let rows = chunks.iter().flat_map(|c| &c.rows);
            let body: String = rows.map(|(mark, l)| format!("{mark}{l}\n")).collect();
            let diff = format!("--- a/{PATH}\n+++ b/{PATH}\n{numbers}\n{body}");
            prop_assert_eq!(parse(&diff), None);
        }

        #[test]
        fn damaged_patches_never_panic(
            script in scripts(),
            damage in damages(),
            text in garbage(),
        ) {
            let patch = damage.to(&script.render(&script.chunks(), None));
            let files = parse(&patch);
            if matches!(damage, Damage::Cut(_)) && !is_closed(&patch) {
                prop_assert_eq!(&files, &None, "{}", patch);
            }
            for file in files.into_iter().flatten() {
                if let Op::Update(hunks) = file.op {
                    apply(&script.old_text(), &hunks);
                    apply(&text, &hunks);
                }
            }
            parse(&text);
        }
    }

    /// The generators must reach each situation in a sixteenth of the cases,
    /// so the properties above can't pass without testing anything.
    #[test]
    fn generator_reaches_the_code() {
        const WHAT: [&str; 11] = [
            "several hunks",
            "repeated old block",
            "repeated old block found by its anchor or the end of the file",
            "anchor",
            "end of file marker",
            "append before another hunk",
            "CRLF file",
            "no final newline",
            "context that looks like a marker",
            "absent context refused",
            "cut patch refused",
        ];
        let hits: [Cell<u32>; WHAT.len()] = Default::default();
        TestRunner::new(config())
            .run(
                &(scripts(), any::<Index>(), damages()),
                |(script, pick, damage)| {
                    let file = script.old();
                    let text = script.old_text();
                    let chunks = script.chunks();
                    let patch = script.render(&chunks, None);
                    let repeats = |c: &Chunk| {
                        let old = side(&c.rows, '+');
                        let copies = (0..file.len()).filter(|&i| file[i..].starts_with(&old));
                        !old.is_empty() && copies.count() > 1
                    };
                    let appends = |c: &Chunk| c.rows.iter().all(|r| r.0 == '+');
                    let marker = |r: &Row| r.0 == ' ' && r.1.starts_with("*** ");
                    let refused = match with_absent_line(&chunks, pick) {
                        Some(absent) => patched(&script.render(&absent, None), &text)?.is_none(),
                        None => false,
                    };
                    let reached = [
                        chunks.len() > 1,
                        chunks.iter().any(repeats),
                        chunks
                            .iter()
                            .any(|c| repeats(c) && (c.eof || c.anchor.is_some())),
                        chunks.iter().any(|c| c.anchor.is_some()),
                        chunks.iter().any(|c| c.eof),
                        chunks.len() > 1 && appends(&chunks[0]),
                        text.contains("\r\n"),
                        !text.is_empty() && !text.ends_with('\n'),
                        chunks.iter().flat_map(|c| &c.rows).any(marker),
                        refused,
                        matches!(damage, Damage::Cut(_)) && parse(&damage.to(&patch)).is_none(),
                    ];
                    for (n, hit) in hits.iter().zip(reached) {
                        n.set(n.get() + u32::from(hit));
                    }
                    Ok(())
                },
            )
            .unwrap();
        for (what, n) in WHAT.iter().zip(&hits) {
            println!("{what}: {}", n.get());
            assert!(n.get() >= config().cases / 16, "{what}: only {}", n.get());
        }
    }
}
