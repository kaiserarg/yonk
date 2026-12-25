//! Terraform `*.tf` files: refuse a clean line merge that leaves an argument
//! twice in one block.
//!
//! These files are not merged by block: the result is always git's line
//! merge. Only where that merge is clean and repeats an argument in a block
//! more often than base, ours and theirs each do ([`added_twice`]) does the
//! caller write a whole-file conflict instead: both sides added the argument
//! in different places, and `terraform validate` refuses such a file. Equal
//! lines conflict too.
//!
//! - **Judged**: the arguments (`name = value`) of every block, at any depth.
//!   Each block is judged on its own: two `ingress` blocks that both hold `n`
//!   are not a repeat.
//! - **Not judged**: names in comments, strings, heredocs and object values;
//!   blocks, which may repeat, so two definitions of one resource are not
//!   reported here. A repeat that one side already has is not new either when
//!   the other side renames its block.
//!
//! The reader is a small scanner, not a full parser. It gives up on the whole
//! file (git's result is kept) on a character HCL doesn't use outside strings
//! and comments (templates), an unclosed string, comment, heredoc, bracket or
//! block, blocks or `${` nested deeper than [`MAX_DEPTH`], `$$${` (its meaning
//! is unclear), an argument outside a block, and any item it doesn't know.

use std::collections::{HashMap, HashSet};

use super::MAX_CLASH_KEY_CHARS;

/// Deepest nesting of blocks, and of `${` in strings, read; a deeper file is
/// not judged.
const MAX_DEPTH: usize = 64;

/// The first argument, with its block (`resource.aws_x.a.ingress.n`), that
/// `merged` repeats in one block more often than each of `sides` (base, ours,
/// theirs) does. `None` when there is none or a version can't be read with
/// certainty.
pub(super) fn added_twice(sides: [&str; 3], merged: &str) -> Option<String> {
    let Read {
        surplus: mut twice,
        blocks,
    } = read(merged)?;
    if twice.is_empty() {
        return None;
    }
    for side in sides {
        let had = read(side)?;
        twice.retain(|key, n| {
            let (path, name) = key;
            // The side's own repeat, in a block that the other side renamed.
            let renamed = !had.blocks.contains(path)
                && had
                    .surplus
                    .iter()
                    .any(|((p, m), had_n)| m == name && had_n >= n && !blocks.contains(p));
            !renamed && *n > had.surplus.get(key).copied().unwrap_or(0)
        });
    }
    let (path, name) = twice.into_keys().min()?;
    Some(label(&path, name))
}

/// `path` and `name` joined with dots, without the outer blocks that would
/// push the name past the length the marker is cut to.
fn label(mut path: &[&str], name: &str) -> String {
    loop {
        let key = format!("{}.{name}", path.join("."));
        match path {
            [_, rest @ ..] if !rest.is_empty() && key.chars().count() > MAX_CLASH_KEY_CHARS => {
                path = rest;
            }
            _ => return key,
        }
    }
}

/// The type and labels of a block and of every block around it, outermost
/// first.
type Path<'a> = Vec<&'a str>;

#[derive(Default)]
struct Read<'a> {
    /// Surplus copies by block path and argument name.
    surplus: HashMap<(Path<'a>, &'a str), usize>,
    /// The path of every block.
    blocks: HashSet<Path<'a>>,
}

/// An open block.
struct Frame<'a> {
    path: Path<'a>,
    /// How often each argument is set. Kept here, not by path: two blocks may
    /// have one path.
    args: HashMap<&'a str, usize>,
}

/// The arguments `text` repeats within a block; `None` when that is not
/// certain. Not recursive: blocks may nest deeper than the stack.
fn read(text: &str) -> Option<Read<'_>> {
    let mut cursor = Cursor::new(text);
    let mut read = Read::default();
    let mut open: Vec<Frame<'_>> = Vec::new();
    loop {
        let closes = match cursor.next()? {
            Tok::Newline => false,
            Tok::End => return open.is_empty().then_some(read),
            Tok::Close(b'}') => true,
            Tok::Ident(name) => match cursor.next()? {
                Tok::Eq => {
                    *open.last_mut()?.args.entry(name).or_insert(0) += 1;
                    cursor.value()?
                }
                first => {
                    if open.len() >= MAX_DEPTH {
                        return None;
                    }
                    let mut path = open.last().map(|f| f.path.clone()).unwrap_or_default();
                    path.push(name);
                    cursor.labels(first, &mut path)?;
                    read.blocks.insert(path.clone());
                    open.push(Frame {
                        path,
                        args: HashMap::new(),
                    });
                    false
                }
            },
            _ => return None,
        };
        if !closes {
            continue;
        }
        let Frame { path, args } = open.pop()?;
        for (name, n) in args {
            if n > 1 {
                *read.surplus.entry((path.clone(), name)).or_insert(0) += n - 1;
            }
        }
        match cursor.next()? {
            Tok::Newline => {}
            Tok::End => return open.is_empty().then_some(read),
            _ => return None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    Ident(&'a str),
    /// The raw text between the quotes.
    Str(&'a str),
    Newline,
    /// A single `=`.
    Eq,
    /// `{`, `[` or `(`.
    Open(u8),
    /// `}`, `]` or `)`.
    Close(u8),
    Comma,
    /// A number, a heredoc or another operator.
    Other,
    /// The end of the file.
    End,
}

/// Reads tokens one by one. Every method that returns an `Option` returns
/// `None` when the text can't be read with certainty.
struct Cursor<'a> {
    text: &'a str,
    /// The next byte.
    at: usize,
    /// How many `${` and `%{` are open around it.
    depth: usize,
}

impl<'a> Cursor<'a> {
    fn new(text: &'a str) -> Self {
        Cursor {
            text: text.strip_prefix('\u{feff}').unwrap_or(text),
            at: 0,
            depth: 0,
        }
    }

    fn peek(&self) -> Option<u8> {
        self.text.as_bytes().get(self.at).copied()
    }

    /// Skip `s` if it is next; whether it was.
    fn eat(&mut self, s: &str) -> bool {
        let rest = self.text.as_bytes().get(self.at..).unwrap_or_default();
        let found = rest.starts_with(s.as_bytes());
        if found {
            self.at += s.len();
        }
        found
    }

    /// The next token, without the comments before it.
    fn next(&mut self) -> Option<Tok<'a>> {
        loop {
            let Some(b) = self.peek() else {
                return Some(Tok::End);
            };
            if self.eat("#") || self.eat("//") {
                let rest = self.text.get(self.at..)?;
                self.at += rest.find('\n').unwrap_or(rest.len());
                continue;
            }
            if self.eat("/*") {
                self.at += self.text.get(self.at..)?.find("*/")? + 2;
                continue;
            }
            if self.eat("\n") || self.eat("\r\n") {
                return Some(Tok::Newline);
            }
            if self.eat("<<") {
                self.heredoc()?;
                return Some(Tok::Other);
            }
            if ["==", "!=", "<=", ">=", "=>"].iter().any(|op| self.eat(op)) {
                return Some(Tok::Other);
            }
            if let Some(word) = self.word() {
                let is_number = word.starts_with(|c: char| c.is_numeric());
                return Some(if is_number {
                    Tok::Other
                } else {
                    Tok::Ident(word)
                });
            }
            self.at += 1;
            return Some(match b {
                b' ' | b'\t' => continue,
                b'"' => Tok::Str(self.string()?),
                b'=' => Tok::Eq,
                b',' => Tok::Comma,
                b'{' | b'[' | b'(' => Tok::Open(b),
                b'}' | b']' | b')' => Tok::Close(b),
                b'+' | b'-' | b'*' | b'/' | b'%' | b'&' | b'|' | b'!' | b'<' | b'>' | b'?'
                | b':' | b'.' | b'~' => Tok::Other,
                _ => return None,
            });
        }
    }

    /// Skip an identifier or a number (`n-a` is one name).
    fn word(&mut self) -> Option<&'a str> {
        let rest = self.text.get(self.at..)?;
        if rest.starts_with('-') {
            return None;
        }
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '-'))
            .unwrap_or(rest.len());
        self.at += end;
        rest.get(..end).filter(|word| !word.is_empty())
    }

    /// Skip the rest of a string whose first quote was just read; its text.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.at;
        loop {
            let b = self.peek()?;
            match b {
                b'"' => {
                    let text = self.text.get(start..self.at)?;
                    self.at += 1;
                    return Some(text);
                }
                b'\n' => return None,
                b'\\' => {
                    self.at += 1;
                    if self.peek()? == b'\n' {
                        return None;
                    }
                    self.at += 1;
                }
                _ => self.template_byte(b)?,
            }
        }
    }

    /// Skip a heredoc whose `<<` was just read, up to the line break after its
    /// end marker.
    fn heredoc(&mut self) -> Option<()> {
        self.eat("-");
        let marker = self
            .word()
            .filter(|word| !word.starts_with(|c: char| c.is_numeric()))?;
        if !(self.eat("\n") || self.eat("\r\n")) {
            return None;
        }
        loop {
            // At the start of a line.
            let rest = self.text.get(self.at..)?;
            let line = rest.get(..rest.find('\n')?)?;
            if line.trim() == marker {
                self.at += line.strip_suffix('\r').unwrap_or(line).len();
                return Some(());
            }
            loop {
                let b = self.peek()?;
                if b == b'\n' {
                    self.at += 1;
                    break;
                }
                self.template_byte(b)?;
            }
        }
    }

    /// Skip `b`, the next byte of a string or heredoc, with the whole `${...}`
    /// or `%{...}` that it may start.
    fn template_byte(&mut self, b: u8) -> Option<()> {
        self.at += 1;
        if !matches!(b, b'$' | b'%') {
            return Some(());
        }
        let mut run = 1;
        while self.peek() == Some(b) {
            self.at += 1;
            run += 1;
        }
        if self.peek() != Some(b'{') {
            return Some(());
        }
        self.at += 1;
        match run {
            1 => self.interpolation(),
            // `$${` is a literal `${`.
            2 => Some(()),
            _ => None,
        }
    }

    /// Skip the rest of a `${` or `%{`, to its `}`.
    fn interpolation(&mut self) -> Option<()> {
        if self.depth >= MAX_DEPTH {
            return None;
        }
        self.depth += 1;
        let mut open = Vec::new();
        loop {
            match self.next()? {
                Tok::Open(b) => open.push(b),
                Tok::Close(b'}') if open.is_empty() => break,
                Tok::Close(b) => close(&mut open, b)?,
                Tok::End => return None,
                _ => {}
            }
        }
        self.depth -= 1;
        Some(())
    }

    /// Skip the value of an argument and what ends it: a line break, or the
    /// `}` of the block. Whether it was the `}`.
    fn value(&mut self) -> Option<bool> {
        let mut open = Vec::new();
        let mut is_empty = true;
        loop {
            let tok = self.next()?;
            match tok {
                Tok::Open(b) => open.push(b),
                Tok::End => return None,
                Tok::Newline | Tok::Close(b'}') if open.is_empty() => {
                    return (!is_empty).then_some(tok != Tok::Newline);
                }
                Tok::Close(b) => close(&mut open, b)?,
                Tok::Eq | Tok::Comma if open.is_empty() => return None,
                _ => {}
            }
            is_empty = false;
        }
    }

    /// Add the labels of a block, of which `tok` is the first or its `{`, to
    /// `path`, and skip the `{`.
    fn labels(&mut self, mut tok: Tok<'a>, path: &mut Path<'a>) -> Option<()> {
        loop {
            match tok {
                Tok::Str(label) | Tok::Ident(label) => path.push(label),
                Tok::Open(b'{') => return Some(()),
                _ => return None,
            }
            tok = self.next()?;
        }
    }
}

/// Close the innermost of the `open` brackets with `b`; `None` when it is of
/// another kind.
fn close(open: &mut Vec<u8>, b: u8) -> Option<()> {
    matches!((open.pop()?, b), (b'{', b'}') | (b'[', b']') | (b'(', b')')).then_some(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The repeats of `text` as `block.name` and surplus, sorted.
    fn surplus(text: &str) -> Option<Vec<(String, usize)>> {
        let mut all: Vec<_> = read(text)?
            .surplus
            .into_iter()
            .map(|((path, name), n)| (format!("{}.{name}", path.join(".")), n))
            .collect();
        all.sort();
        Some(all)
    }

    #[test]
    fn repeated_arguments() {
        let cases: &[(&str, &[(&str, usize)])] = &[
            ("", &[]),
            ("\u{feff}# c", &[]),
            ("t {}", &[]),
            ("t {\n  n = 1\n  n = 2\n  n = 3\n}", &[("t.n", 2)]),
            ("t {\r\n  n = 1\r\n  n = 2\r\n}\r\n", &[("t.n", 1)]),
            ("t \"a\" b {\n n = 1\n n = 2 }\n", &[("t.a.b.n", 1)]),
            // Each block counts on its own; equal paths add up.
            ("t {\n i { n = 1 }\n i { n = 2 }\n n = 3\n}\n", &[]),
            (
                "t {\n i {\n n = 1\n n = 2\n }\n i {\n n = 1\n n = 2\n }\n}\n",
                &[("t.i.n", 2)],
            ),
            // Names.
            ("t {\n n-a = 1\n n = 2\n n_a = 3\n N = 4\n}\n", &[]),
            ("t {\n é1 = 1\n é1 = 2\n _ = 1\n}\n", &[("t.é1", 1)]),
            // Not arguments: operators, object keys, comments.
            (
                "t {\n n = a == 1 && n != 2 || n <= 3 || n >= 4 ? -n : !n\n}\n",
                &[],
            ),
            (
                "t {\n n = {\n  n = 1\n  n = 2, n : 3\n }\n m = [\n  n,\n  (n)\n ]\n o = { for n in m : n => n... }\n}\n",
                &[],
            ),
            ("t { # n = 1 }\n // n = 1 \"\n /* n = 1\n } */ n = 2\n}\n", &[]),
            ("t {\n n = 1 /* \n */\n n = 2 # x\n}\n", &[("t.n", 1)]),
            // Strings.
            (
                "t {\n n = \"${v[\"}\"]} ${{ a = \"}\" }.a}\"\n n = \"\\\"}\"\n}\n",
                &[("t.n", 1)],
            ),
            (
                "t {\n n = \"$${ %%{ $ % $5 100%\"\n n = \"%{ if a }}%{ endif ~}\"\n}\n",
                &[("t.n", 1)],
            ),
            ("t {\n n = \"\\é${\n a /* } */\n }\"\n n = 2\n}\n", &[("t.n", 1)]),
            // Heredocs.
            (
                "t {\n n = <<E\n } \" \\\n n = 1\n E E\n $${ ${a[\"}\"]}\n  E  \n n = 2\n}\n",
                &[("t.n", 1)],
            ),
            (
                "t {\r\n n = f(<<-E-1\r\n  }\r\n  E-1\r\n )\r\n n = 2\r\n}\r\n",
                &[("t.n", 1)],
            ),
            (
                "t {\n n = <<E\n${<<F\nE\nF\n}\nE\n n = 2\n}\n",
                &[("t.n", 1)],
            ),
        ];
        for (text, want) in cases {
            let want: Vec<_> = want.iter().map(|(k, n)| (k.to_string(), *n)).collect();
            assert_eq!(surplus(text), Some(want), "{text:?}");
        }
    }

    #[test]
    fn unreadable_text() {
        for text in [
            // Items.
            "n = 1\n",
            "t",
            "t {\n a\n}\n",
            "t\n{\n}\n",
            "t \"a\"\n{\n}\n",
            "t {\n {{ x }}\n}\n",
            "t {\n \"n\" = 1\n}\n",
            "t {\n 1n = 1\n}\n",
            "t = {\n}\n",
            "}\n",
            "t {\n}\n}\n",
            "t {\n",
            "t {\n i {\n }\n",
            "t { } u { }\n",
            "t { i { } }\n",
            // Values.
            "t {\n n =\n}\n",
            "t { n = }\n",
            "t { n = 1",
            "t {\n n = 1, m = 2\n}\n",
            "t {\n n = 1 m = 2\n}\n",
            "t {\n n = [1}\n}\n",
            "t {\n n = 1)\n}\n",
            "t {\n n = [1\n}\n",
            // Characters.
            "t {\r}\n",
            "t { n = @ }\n",
            "t { n = 1; }\n",
            "t { n = $a }\n",
            "t { n = 'a' }\n",
            "t { n = `a` }\n",
            "t { n = \u{a0}1 }\n",
            // Comments and strings.
            "/* x",
            "t {\n n = \"a\n}\n",
            "t {\n n = \"a\\\n\"\n}\n",
            "t { n = \"\\",
            "t { n = \"$$${\" }\n",
            "t { n = \"%%%{\" }\n",
            "t { n = \"${a\" }\n",
            "t { n = \"${(a}\" }\n",
            // Heredocs.
            "t {\n n = 1 << 2\n}\n",
            "t {\n n = <<\"E\"\nE\n}\n",
            "t {\n n = <<1E\n1E\n}\n",
            "t {\n n = <<E x\nE\n}\n",
            "t {\n n = <<E\n}\n",
            "t {\n n = <<E\nE",
            "t {\n n = <<E\n${\nE\n}\n",
        ] {
            assert_eq!(surplus(text), None, "{text:?}");
        }
    }

    #[test]
    fn nesting_is_limited() {
        let blocks = |n: usize| format!("{}{}", "t {\n".repeat(n), "}\n".repeat(n));
        assert!(read(&blocks(MAX_DEPTH)).is_some());
        assert!(read(&blocks(MAX_DEPTH + 1)).is_none());
        let strings = |n: usize| {
            let (start, end) = ("\"${".repeat(n), "}\"".repeat(n));
            format!("t {{\n n = {start}a{end}\n}}\n")
        };
        assert!(read(&strings(MAX_DEPTH)).is_some());
        assert!(read(&strings(MAX_DEPTH + 1)).is_none());
        assert!(read(&strings(100_000)).is_none());
        // Strings after one another don't nest.
        let row = "\"${a}\", ".repeat(MAX_DEPTH + 1);
        assert!(read(&format!("t {{\n n = [{row}]\n}}\n")).is_some());
    }

    #[test]
    fn labels_keep_the_name() {
        let long = "x".repeat(MAX_CLASH_KEY_CHARS - 10);
        assert_eq!(label(&["a", "b"], "n"), "a.b.n");
        assert_eq!(
            label(&["resource", "t", &long, "ingress"], "n"),
            format!("{long}.ingress.n")
        );
        let longer = format!("{long}x");
        assert_eq!(label(&["resource", &longer, "ingress"], "n"), "ingress.n");
        let only = "x".repeat(100);
        assert_eq!(label(&["a", &only], "n"), format!("{only}.n"));
    }
}
