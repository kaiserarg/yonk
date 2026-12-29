//! `*.proto` files: refuse a clean line merge that leaves a name twice in one
//! block.
//!
//! These files are not merged by block: the result is always git's line
//! merge. Only where that merge is clean and repeats a name in a block more
//! often than base, ours and theirs each do ([`added_twice`]) does the caller
//! write a whole-file conflict instead: both sides added the name in different
//! places, and `protoc` refuses such a file. Equal lines conflict too.
//!
//! - **Judged**: the fields of `message`, `group` and `extend` blocks, the
//!   values of `enum` blocks and the methods of `service` blocks, at any
//!   depth. The fields of a `oneof` belong to the message around it. Each
//!   block is judged on its own: two blocks that both hold `n` are not a
//!   repeat, not even two `extend` blocks of one type.
//! - **Not judged**: names in comments, strings, options, `reserved`
//!   statements and method bodies; the names of messages, enums, services and
//!   oneofs, so two definitions of one type are not reported here; field
//!   numbers (`checks::proto_numbers` looks at those).
//!
//! The reader is a small scanner, not a full parser. It gives up on the whole
//! file (git's result is kept) on a character Protocol Buffers don't use
//! outside strings and comments (templates), an unclosed string, comment,
//! bracket or block, blocks nested deeper than [`MAX_DEPTH`], and any
//! statement it doesn't know.

use std::collections::{HashMap, HashSet};

/// Deepest nesting of blocks read; a deeper file is not judged.
const MAX_DEPTH: usize = 64;

/// The first name, with its block (`Outer.Inner.n`), that `merged` repeats in
/// one block more often than each of `sides` (base, ours, theirs) does. `None`
/// when there is none or a version can't be read with certainty.
pub(super) fn added_twice(sides: [&str; 3], merged: &str) -> Option<String> {
    let mut twice = repeats(merged)?;
    if twice.is_empty() {
        return None;
    }
    for side in sides {
        let had = repeats(side)?;
        twice.retain(|key, n| *n > had.get(key).copied().unwrap_or(0));
    }
    let (block, name) = twice.into_keys().min()?;
    Some(format!("{}.{name}", block.join(".")))
}

/// Surplus copies by block path (`["Outer", "Inner"]`) and member name.
type Repeats<'a> = HashMap<(Vec<&'a str>, &'a str), usize>;

/// The names `text` repeats within a block; `None` when that is not certain.
fn repeats(text: &str) -> Option<Repeats<'_>> {
    let mut reader = Reader {
        toks: tokens(text)?,
        at: 0,
        open: Vec::new(),
        repeats: HashMap::new(),
    };
    while reader.peek().is_some() {
        reader.statement()?;
    }
    reader.open.is_empty().then_some(reader.repeats)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    /// An identifier, a keyword or a number.
    Word(&'a str),
    Str,
    Punct(u8),
}

/// The tokens of `text`, without comments; `None` when it holds something
/// that is not Protocol Buffers.
fn tokens(text: &str) -> Option<Vec<Tok<'_>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bytes = text.as_bytes();
    let mut toks = Vec::new();
    let mut at = 0;
    while let Some(&b) = bytes.get(at) {
        let start = at;
        at += 1;
        match b {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => {}
            b'/' if bytes.get(at) == Some(&b'/') => {
                let rest = bytes.get(at..)?;
                at += rest.iter().position(|b| *b == b'\n').unwrap_or(rest.len());
            }
            b'/' if bytes.get(at) == Some(&b'*') => {
                at += 1;
                at += text.get(at..)?.find("*/")? + 2;
            }
            b'"' | b'\'' => {
                at = after_string(bytes, at, b)?;
                toks.push(Tok::Str);
            }
            b'{' | b'}' | b'[' | b']' | b'(' | b')' | b'<' | b'>' | b';' | b'=' | b',' | b'.'
            | b':' | b'-' | b'+' | b'/' => toks.push(Tok::Punct(b)),
            _ if is_word(b) => {
                while bytes.get(at).copied().is_some_and(is_word) {
                    at += 1;
                }
                toks.push(Tok::Word(text.get(start..at)?));
            }
            _ => return None,
        }
    }
    Some(toks)
}

/// The position after the string whose text starts at `at` and that `quote`
/// ends; `None` when it is not closed on its line.
fn after_string(bytes: &[u8], mut at: usize, quote: u8) -> Option<usize> {
    loop {
        let b = *bytes.get(at)?;
        at += 1;
        match b {
            b'\n' => return None,
            b'\\' => {
                if *bytes.get(at)? == b'\n' {
                    return None;
                }
                at += 1;
            }
            _ if b == quote => return Some(at),
            _ => {}
        }
    }
}

fn is_word(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn is_number(word: &str) -> bool {
    word.starts_with(|c: char| c.is_ascii_digit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// Also the body of a `group`.
    Message,
    /// Its fields are the enclosing message's.
    Oneof,
    Extend,
    Enum,
    Service,
}

/// An open block.
struct Frame<'a> {
    kind: Kind,
    name: &'a str,
    /// The members so far. Kept here, not by path: two blocks may have one
    /// path.
    seen: HashSet<&'a str>,
}

struct Reader<'a> {
    toks: Vec<Tok<'a>>,
    /// The next token.
    at: usize,
    /// The blocks around the next token, outermost first.
    open: Vec<Frame<'a>>,
    repeats: Repeats<'a>,
}

/// Every method that returns an `Option` returns `None` when the text can't
/// be read with certainty.
impl<'a> Reader<'a> {
    fn peek(&self) -> Option<Tok<'a>> {
        self.toks.get(self.at).copied()
    }

    /// The word `ahead` tokens after the next one.
    fn word_at(&self, ahead: usize) -> Option<&'a str> {
        match self.toks.get(self.at + ahead) {
            Some(Tok::Word(word)) => Some(word),
            _ => None,
        }
    }

    /// Skip the next token if it is `punct`; whether it was.
    fn eat(&mut self, punct: u8) -> bool {
        let found = self.peek() == Some(Tok::Punct(punct));
        self.at += usize::from(found);
        found
    }

    fn expect(&mut self, punct: u8) -> Option<()> {
        self.eat(punct).then_some(())
    }

    fn name(&mut self) -> Option<&'a str> {
        let word = self.word_at(0).filter(|w| !is_number(w))?;
        self.at += 1;
        Some(word)
    }

    fn number(&mut self) -> Option<()> {
        self.word_at(0).filter(|w| is_number(w))?;
        self.at += 1;
        Some(())
    }

    /// Read one statement, or the start or end of a block. Not recursive:
    /// input may nest deeper than the stack.
    fn statement(&mut self) -> Option<()> {
        if self.eat(b';') {
            return Some(());
        }
        if self.eat(b'}') {
            return self.open.pop().map(|_| ());
        }
        let block = self.open.last().map(|frame| frame.kind);
        // Edition 2024: `export message M {`. Else it is the type of a field.
        if matches!(block, None | Some(Kind::Message))
            && matches!(self.word_at(0), Some("export" | "local"))
            && matches!(self.word_at(1), Some("message" | "enum"))
            && self.word_at(2).is_some()
        {
            self.at += 1;
        }
        // A field's type may start with a dot, which is no word.
        let word = self.word_at(0).unwrap_or_default();
        match (block, word) {
            (None, "syntax" | "edition" | "import" | "package" | "option")
            | (Some(Kind::Message), "option" | "reserved" | "extensions")
            | (Some(Kind::Enum), "option" | "reserved")
            | (Some(Kind::Oneof | Kind::Service), "option") => self.skip_to(b';'),
            (None | Some(Kind::Message), "message") => self.definition(Kind::Message),
            (None | Some(Kind::Message), "enum") => self.definition(Kind::Enum),
            (None | Some(Kind::Message), "extend") => self.definition(Kind::Extend),
            (None, "service") => self.definition(Kind::Service),
            (Some(Kind::Message), "oneof") => self.definition(Kind::Oneof),
            (Some(Kind::Message | Kind::Oneof | Kind::Extend), _) => self.field(),
            (Some(Kind::Enum), _) => self.enum_value(),
            (Some(Kind::Service), "rpc") => self.method(),
            (None | Some(Kind::Service), _) => None,
        }
    }

    /// `message Name {`, or another keyword; `extend` has a type for a name.
    fn definition(&mut self, kind: Kind) -> Option<()> {
        self.at += 1;
        let name = if kind == Kind::Extend {
            self.type_name()?
        } else {
            self.name()?
        };
        self.expect(b'{')?;
        self.enter(kind, name)
    }

    /// Open a block whose `{` was just read.
    fn enter(&mut self, kind: Kind, name: &'a str) -> Option<()> {
        if self.open.len() >= MAX_DEPTH {
            return None;
        }
        self.open.push(Frame {
            kind,
            name,
            seen: HashSet::new(),
        });
        Some(())
    }

    /// `[label] type name = 1 [options];` or `[label] group Name = 1 {`.
    fn field(&mut self) -> Option<()> {
        if let Some("optional" | "required" | "repeated") = self.word_at(0) {
            self.at += 1;
        }
        let is_group = self.word_at(0) == Some("group");
        if self.type_name()? == "map" && self.eat(b'<') {
            self.type_name()?;
            self.expect(b',')?;
            self.type_name()?;
            self.expect(b'>')?;
        }
        let name = self.name()?;
        self.expect(b'=')?;
        self.number()?;
        self.options()?;
        self.record(name)?;
        if is_group && self.eat(b'{') {
            return self.enter(Kind::Message, name);
        }
        self.expect(b';')
    }

    /// `NAME = 1 [options];`.
    fn enum_value(&mut self) -> Option<()> {
        let name = self.name()?;
        self.expect(b'=')?;
        self.eat(b'-');
        self.number()?;
        self.options()?;
        self.expect(b';')?;
        self.record(name)
    }

    /// `rpc Name (A) returns (stream B);`, or with a `{...}` for the `;`.
    fn method(&mut self) -> Option<()> {
        self.at += 1;
        let name = self.name()?;
        self.expect(b'(')?;
        self.skip_to(b')')?;
        if self.name()? != "returns" {
            return None;
        }
        self.expect(b'(')?;
        self.skip_to(b')')?;
        if self.eat(b'{') {
            self.skip_to(b'}')?;
        } else {
            self.expect(b';')?;
        }
        self.record(name)
    }

    /// Count `name` as a member of the innermost block that is not a `oneof`.
    fn record(&mut self, name: &'a str) -> Option<()> {
        let owner = self.open.iter_mut().rfind(|f| f.kind != Kind::Oneof)?;
        if !owner.seen.insert(name) {
            let blocks = self.open.iter().filter(|f| f.kind != Kind::Oneof);
            let path = blocks.map(|f| f.name).collect();
            *self.repeats.entry((path, name)).or_insert(0) += 1;
        }
        Some(())
    }

    /// Read `a`, `a.b` or `.a.b`; its last part.
    fn type_name(&mut self) -> Option<&'a str> {
        self.eat(b'.');
        let mut last = self.name()?;
        while self.eat(b'.') {
            last = self.name()?;
        }
        Some(last)
    }

    /// Skip `[...]`, if it is next.
    fn options(&mut self) -> Option<()> {
        if self.eat(b'[') {
            self.skip_to(b']')?;
        }
        Some(())
    }

    /// Skip past the next `end` outside the brackets opened on the way.
    fn skip_to(&mut self, end: u8) -> Option<()> {
        let mut closers = Vec::new();
        loop {
            let tok = self.peek()?;
            self.at += 1;
            let Tok::Punct(b) = tok else {
                continue;
            };
            if closers.is_empty() && b == end {
                return Some(());
            }
            match b {
                b'{' => closers.push(b'}'),
                b'[' => closers.push(b']'),
                b'(' => closers.push(b')'),
                b'}' | b']' | b')' if closers.pop() != Some(b) => return None,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_names() {
        /// A text and its repeats, `None` when that is not certain.
        type Case<'a> = (&'a str, Option<&'a [(&'a str, usize)]>);
        let n: &[(&str, usize)] = &[("M.n", 1)];
        let cases: &[Case<'_>] = &[
            ("", Some(&[])),
            (
                "\u{feff}syntax = \"proto3\"; package a.b; import public 'x'; option (o) = {n: 1};;",
                Some(&[]),
            ),
            (
                "edition = \"2024\"; import option \"x\"; message M {}",
                Some(&[]),
            ),
            // Fields.
            (
                "message M { int32 n = 1; optional .a.B n = 0x2; repeated a.B n = 3 [(o) = {a: [1]}, d = '];']; }",
                Some(&[("M.n", 2)]),
            ),
            ("message M { map<string, .a.B> n = 1; map n = 2; }", Some(n)),
            (
                "message M { optional group N = 1 { int32 n = 1; } group N = 2 [o = 1] { int32 n = 1; int32 n = 2; } }",
                Some(&[("M.N", 1), ("M.N.n", 1)]),
            ),
            (
                "message M { int32 message = 1; int32 message = 2; }",
                Some(&[("M.message", 1)]),
            ),
            // A oneof's fields are the message's.
            (
                "message M { oneof o { option (x) = 1; int32 n = 1; } oneof p { int32 n = 2; } int32 n = 3; }",
                Some(&[("M.n", 2)]),
            ),
            (
                "message M { oneof o { group G = 1 { int32 n = 1; int32 n = 2; } } }",
                Some(&[("M.G.n", 1)]),
            ),
            // Extend blocks, by the last part of the type.
            (
                "extend .a.M { int32 n = 1; int32 n = 2; } message X { extend M { int32 n = 1; int32 n = 2; } }",
                Some(&[("M.n", 1), ("X.M.n", 1)]),
            ),
            ("extend M { int32 n = 1; } extend M { int32 n = 2; }", Some(&[])),
            // Enums and services.
            (
                "enum E { option allow_alias = true; reserved 5, 7 to max; reserved \"N\"; N = 0; N = -1 [deprecated = true]; }",
                Some(&[("E.N", 1)]),
            ),
            (
                "service S { option (o) = 1; rpc N (A) returns (stream .a.B); rpc N (stream A) returns (B) { option (h) = { get: \"/n\" }; }; }",
                Some(&[("S.N", 1)]),
            ),
            // Blocks are judged on their own, also with one path.
            ("message M { int32 n = 1; } message M { int32 n = 1; }", Some(&[])),
            (
                "message A { message X { int32 n = 1; } int32 n = 1; } message B { message X { int32 n = 1; } }",
                Some(&[]),
            ),
            // Not members.
            (
                "message M { int32 n = 1; // int32 n = 2;\n /* int32 n = 2; \n*/ reserved \"n\"; reserved n; extensions 4 to max [declaration = {n: 1}]; option n = 1; }",
                Some(&[]),
            ),
            ("message M { int32 n = 1; // \r int32 n = 2;\n}", Some(&[])),
            // Visibility, or a type of that name.
            (
                "export message M { local enum E { A = 0; A = 1; } local n = 1; export n = 2; }",
                Some(&[("M.E.A", 1), ("M.n", 1)]),
            ),
            (
                "message M { local message = 1; int32 message = 2; }",
                Some(&[("M.message", 1)]),
            ),
            // Not certain.
            ("T { }", None),
            ("message", None),
            ("message {}", None),
            ("message 1 {}", None),
            ("message M {", None),
            ("message M { int32 n = 1; int32 n = 2;", None),
            ("}", None),
            ("message M { } }", None),
            ("message M { int32 n = 1 }", None),
            ("message M { int32 n; }", None),
            ("message M { int32 n = x; }", None),
            ("message M { int32 n = -1; }", None),
            ("message M { int32 n = 1 [; }", None),
            ("message M { int32 n = 1 [(a]) = 1]; }", None),
            ("message M { map<string> n = 1; }", None),
            ("message M { int32 n = 1 { } }", None),
            ("message M { service S { } }", None),
            ("message M { oneof o { message N { } } }", None),
            ("message M { option a = 1 }", None),
            ("enum E { A; }", None),
            ("enum E { int32 A = 1; }", None),
            ("service S { rpc N (A); }", None),
            ("service S { rpc N (A) return (B); }", None),
            ("service S { rpc N (A) returns (B) }", None),
            ("service S { stream N (A, B); }", None),
            ("local message", None),
            ("import \"a", None),
            ("import \"a\n\";", None),
            ("import \"a\\\n\";", None),
            ("import \"a\\", None),
            ("import \"a';", None),
            ("/* a", None),
            ("/*/", None),
            ("<<<<<<< ours\n", None),
            ("{{ a }}", None),
            ("message M { {% if a %} }", None),
            ("é", None),
        ];
        for (text, want) in cases {
            let got = repeats(text).map(|all| {
                let mut all: Vec<_> = all
                    .into_iter()
                    .map(|((path, name), n)| (format!("{}.{name}", path.join(".")), n))
                    .collect();
                all.sort();
                all
            });
            let want = want.map(|w| w.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect());
            assert_eq!(got, want, "{text:?}");
        }
    }

    #[test]
    fn nesting_is_limited() {
        let nested = |depth: usize| {
            let open = "message A { ".repeat(depth);
            format!("{open} int32 n = 1; int32 n = 2; {}", "}".repeat(depth))
        };
        assert_eq!(repeats(&nested(MAX_DEPTH)).map(|r| r.len()), Some(1));
        assert_eq!(repeats(&nested(MAX_DEPTH + 1)), None);
        assert_eq!(repeats(&nested(100_000)), None);
    }
}
