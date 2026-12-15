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
//! from where the last one ended, matched exactly, then ignoring trailing
//! whitespace, then ignoring surrounding whitespace. A hunk that matches
//! nothing makes the whole file unknown (`None`): the hook says nothing about
//! a patch Codex itself would reject.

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
}

const ADD: &str = "*** Add File: ";
const DELETE: &str = "*** Delete File: ";
const UPDATE: &str = "*** Update File: ";
const MOVE: &str = "*** Move to: ";
const END_OF_FILE: &str = "*** End of File";

/// The files `patch` adds or updates, in patch order (deleted files are left
/// out: they hold no new function). `None` when it is not a patch.
pub(crate) fn parse(patch: &str) -> Option<Vec<PatchedFile>> {
    let mut lines = patch.lines().map(|l| l.trim_end_matches('\r')).peekable();
    // Codex accepts whitespace around the envelope lines.
    while lines.peek().is_some_and(|l| l.trim().is_empty()) {
        lines.next();
    }
    if lines.next()?.trim() != "*** Begin Patch" {
        return None;
    }
    let mut out: Vec<PatchedFile> = Vec::new();
    let mut ended = false;
    while let Some(line) = lines.next() {
        let head = line.trim();
        if head == "*** End Patch" {
            ended = true;
            break;
        }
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
            if let Some(l) = lines.next_if(|l| l.trim().starts_with(MOVE)) {
                moved_to = Some(l.trim()[MOVE.len()..].trim().to_owned());
            }
            let mut hunks: Vec<Hunk> = Vec::new();
            while let Some(l) =
                lines.next_if(|l| !l.trim_start().starts_with("*** ") || l.trim() == END_OF_FILE)
            {
                if l.trim() == END_OF_FILE {
                    continue;
                }
                if let Some(rest) = l.strip_prefix("@@") {
                    let anchor = rest.trim();
                    hunks.push(Hunk {
                        anchor: (!anchor.is_empty()).then(|| anchor.to_owned()),
                        ..Hunk::default()
                    });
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
                        h.old.push(l[1..].to_owned());
                        h.new.push(l[1..].to_owned());
                    }
                    // Codex reads a blank line in a hunk as an empty context line.
                    None => {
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
    (ended && out.iter().all(|f| !f.path.is_empty())).then_some(out)
}

/// `text` with `hunks` applied, or `None` when one does not match.
pub(crate) fn apply(text: &str, hunks: &[Hunk]) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let mut at = 0;
    for h in hunks {
        if let Some(anchor) = &h.anchor {
            let i = find(&lines, std::slice::from_ref(anchor), at)?;
            at = i + 1;
        }
        let start = if h.old.is_empty() {
            // A hunk that only adds lines appends them (Codex does the same).
            lines.len()
        } else {
            find(&lines, &h.old, at)?
        };
        let end = start + h.old.len();
        lines.splice(start..end, h.new.iter().cloned());
        at = start + h.new.len();
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Some(out)
}

/// Where `want` first occurs in `lines` at or after `from`: exact, then
/// ignoring trailing whitespace, then ignoring surrounding whitespace.
fn find(lines: &[String], want: &[String], from: usize) -> Option<usize> {
    type LineEq = fn(&str, &str) -> bool;
    let tries: [LineEq; 3] = [
        |a, b| a == b,
        |a, b| a.trim_end() == b.trim_end(),
        |a, b| a.trim() == b.trim(),
    ];
    if want.len() > lines.len() {
        return None;
    }
    let last = lines.len() - want.len();
    for eq in tries {
        if let Some(i) = (from..=last).find(|&i| {
            lines[i..i + want.len()]
                .iter()
                .zip(want)
                .all(|(a, b)| eq(a, b))
        }) {
            return Some(i);
        }
    }
    None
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
}
