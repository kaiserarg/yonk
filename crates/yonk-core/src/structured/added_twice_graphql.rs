//! `*.graphql` and `*.gql` files: refuse a clean line merge that leaves a name
//! twice in one block.
//!
//! These files are not merged by block: the result is always git's line
//! merge. Only where that merge is clean and repeats a name in a block more
//! often than base, ours and theirs each do ([`added_twice`]) does the caller
//! write a whole-file conflict instead: both sides added the name in different
//! places, and no server loads such a schema. Equal lines conflict too.
//!
//! - **Judged**: the fields of `type`, `interface` and `input` blocks and the
//!   values of `enum` blocks, also after `extend`. Each block is judged on its
//!   own: `type T` and `extend type T` that both hold `n` are not a repeat.
//! - **Not judged**: names in descriptions, comments, arguments, default
//!   values and directives; `schema` blocks; operations and fragments, whose
//!   selection sets may repeat a field; two definitions of the same type.
//!
//! The reader is a small scanner, not a full parser. It gives up on the whole
//! file (git's result is kept) on a character GraphQL doesn't use outside
//! strings and comments (templates), an unclosed string or bracket, a bracket
//! closed by another kind, and a judged block whose header or members don't
//! follow the grammar.

use std::collections::{HashMap, HashSet};

/// The first name, with its block (`T.n`), that `merged` repeats in one block
/// more often than each of `sides` (base, ours, theirs) does. `None` when
/// there is none or a version can't be read with certainty.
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
    Some(format!("{block}.{name}"))
}

/// Surplus copies by block name and member name.
type Repeats<'a> = HashMap<(&'a str, &'a str), usize>;

/// The names `text` repeats within a block; `None` when that is not certain.
fn repeats(text: &str) -> Option<Repeats<'_>> {
    let mut reader = Reader {
        toks: tokens(text)?,
        at: 0,
        repeats: HashMap::new(),
    };
    reader.document()?;
    Some(reader.repeats)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Tok<'a> {
    Name(&'a str),
    /// A string or block string.
    Str,
    Num,
    Punct(u8),
}

/// The tokens of `text`, without comments; `None` when it holds something
/// that is not GraphQL.
fn tokens(text: &str) -> Option<Vec<Tok<'_>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let bytes = text.as_bytes();
    // The end of the run of bytes from `from` on for which `part` holds.
    let run = |from: usize, part: fn(u8) -> bool| {
        let rest = bytes.get(from..).unwrap_or_default();
        from + rest.iter().take_while(|b| part(**b)).count()
    };
    let mut toks = Vec::new();
    let mut at = 0;
    while let Some(&b) = bytes.get(at) {
        match b {
            b' ' | b'\t' | b'\r' | b'\n' | b',' => at += 1,
            b'#' => at = run(at, |b| !matches!(b, b'\n' | b'\r')),
            b'"' => {
                at = after_string(bytes, at)?;
                toks.push(Tok::Str);
            }
            b'A'..=b'Z' | b'a'..=b'z' | b'_' => {
                let end = run(at, |b| b.is_ascii_alphanumeric() || b == b'_');
                toks.push(Tok::Name(text.get(at..end)?));
                at = end;
            }
            b'-' | b'0'..=b'9' => {
                at = run(at, |b| {
                    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'+' | b'-')
                });
                toks.push(Tok::Num);
            }
            b'!' | b'$' | b'&' | b'(' | b')' | b'.' | b':' | b'=' | b'@' | b'[' | b']' | b'{'
            | b'}' | b'|' => {
                toks.push(Tok::Punct(b));
                at += 1;
            }
            _ => return None,
        }
    }
    Some(toks)
}

/// The position after the string that opens at `at`; `None` when it is not
/// closed.
fn after_string(bytes: &[u8], mut at: usize) -> Option<usize> {
    const BLOCK: &[u8] = b"\"\"\"";
    if bytes.get(at..)?.starts_with(BLOCK) {
        at += 3;
        loop {
            let rest = bytes.get(at..)?;
            if rest.starts_with(BLOCK) {
                return Some(at + 3);
            }
            // `\"""` is the only escape in a block string.
            let escape = rest.first()? == &b'\\' && rest.get(1..)?.starts_with(BLOCK);
            at += if escape { 4 } else { 1 };
        }
    }
    loop {
        at += 1;
        match bytes.get(at)? {
            b'"' => return Some(at + 1),
            b'\n' | b'\r' => return None,
            b'\\' => {
                at += 1;
                if matches!(bytes.get(at)?, b'\n' | b'\r') {
                    return None;
                }
            }
            _ => {}
        }
    }
}

/// Whether `name` starts a definition, where one may start.
fn is_definition(name: &str) -> bool {
    matches!(
        name,
        "type"
            | "interface"
            | "input"
            | "enum"
            | "scalar"
            | "union"
            | "query"
            | "mutation"
            | "subscription"
            | "fragment"
            | "schema"
            | "directive"
            | "extend"
    )
}

struct Reader<'a> {
    toks: Vec<Tok<'a>>,
    /// The next token.
    at: usize,
    repeats: Repeats<'a>,
}

/// Every method that returns an `Option` returns `None` when the text can't
/// be read with certainty.
impl<'a> Reader<'a> {
    fn peek(&self) -> Option<Tok<'a>> {
        self.toks.get(self.at).copied()
    }

    /// Skip the next token if it is `punct`; whether it was.
    fn eat(&mut self, punct: u8) -> bool {
        let found = self.peek() == Some(Tok::Punct(punct));
        self.at += usize::from(found);
        found
    }

    fn name(&mut self) -> Option<&'a str> {
        let Some(Tok::Name(name)) = self.peek() else {
            return None;
        };
        self.at += 1;
        Some(name)
    }

    fn document(&mut self) -> Option<()> {
        while let Some(tok) = self.peek() {
            if let Tok::Punct(b'(' | b'[' | b'{') = tok {
                self.group()?;
                continue;
            }
            self.at += 1;
            match tok {
                Tok::Name(kind @ ("type" | "interface" | "input" | "enum")) => {
                    let block = self.name()?;
                    if self.header()? {
                        self.body(block, kind == "enum")?;
                    }
                }
                // The next name is no keyword, whatever it is.
                Tok::Name(
                    "scalar" | "union" | "query" | "mutation" | "subscription" | "fragment",
                )
                | Tok::Punct(b'@' | b'=' | b'|' | b'&' | b':' | b'$') => {
                    self.name();
                }
                Tok::Punct(b')' | b']' | b'}') => return None,
                _ => {}
            }
        }
        Some(())
    }

    /// Skip a bracketed group, with the groups in it. Not recursive: input
    /// may nest deeper than the stack.
    fn group(&mut self) -> Option<()> {
        let mut closers = Vec::new();
        loop {
            let tok = self.peek()?;
            self.at += 1;
            match tok {
                Tok::Punct(b'(') => closers.push(b')'),
                Tok::Punct(b'[') => closers.push(b']'),
                Tok::Punct(b'{') => closers.push(b'}'),
                Tok::Punct(b @ (b')' | b']' | b'}')) if closers.pop() != Some(b) => return None,
                _ => {}
            }
            if closers.is_empty() {
                return Some(());
            }
        }
    }

    /// Skip `(...)`, if it is next.
    fn arguments(&mut self) -> Option<()> {
        match self.peek() {
            Some(Tok::Punct(b'(')) => self.group(),
            _ => Some(()),
        }
    }

    fn directives(&mut self) -> Option<()> {
        while self.eat(b'@') {
            self.name()?;
            self.arguments()?;
        }
        Some(())
    }

    /// Skip what stands between a block's name and its `{`, and that too.
    /// `false` when the definition has no body: the next one is up.
    fn header(&mut self) -> Option<bool> {
        let mut after_and = false;
        loop {
            self.directives()?;
            match self.peek() {
                None | Some(Tok::Str) => return Some(false),
                Some(Tok::Name(name)) if !after_and && is_definition(name) => return Some(false),
                Some(Tok::Name(_)) => after_and = false,
                Some(Tok::Punct(b'&')) => after_and = true,
                Some(Tok::Punct(b'{')) => {
                    self.at += 1;
                    return Some(true);
                }
                Some(_) => return None,
            }
            self.at += 1;
        }
    }

    /// Read the members of `block` and its `}`. Keywords are ordinary names
    /// here.
    fn body(&mut self, block: &'a str, is_enum: bool) -> Option<()> {
        let mut seen = HashSet::new();
        while !self.eat(b'}') {
            if self.peek()? == Tok::Str {
                self.at += 1;
            }
            let name = self.name()?;
            if !is_enum {
                self.arguments()?;
                if !self.eat(b':') {
                    return None;
                }
                self.field_type()?;
                if self.eat(b'=') {
                    self.value()?;
                }
            }
            self.directives()?;
            if !seen.insert(name) {
                *self.repeats.entry((block, name)).or_insert(0) += 1;
            }
        }
        Some(())
    }

    fn field_type(&mut self) -> Option<()> {
        if self.peek()? == Tok::Punct(b'[') {
            self.group()?;
        } else {
            self.name()?;
        }
        self.eat(b'!');
        Some(())
    }

    /// Skip a default value.
    fn value(&mut self) -> Option<()> {
        match self.peek()? {
            Tok::Punct(b'[' | b'{') => self.group(),
            Tok::Punct(_) => None,
            _ => {
                self.at += 1;
                Some(())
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
        let cases: &[Case<'_>] = &[
            ("", Some(&[])),
            (
                "\u{feff}type T { n: Int, n: Int n: [Int!]! }",
                Some(&[("T.n", 2)]),
            ),
            ("type T { a: Int }\rtype U { a: Int }", Some(&[])),
            ("type T { n: Int } extend type T { n: Int }", Some(&[])),
            // Blocks without a body.
            ("type A type B { x: Int x: Int }", Some(&[("B.x", 1)])),
            (
                "type A @d(a: {b: 1}) \"\"\"d\"\"\" enum E { X X }",
                Some(&[("E.X", 1)]),
            ),
            ("scalar type type T { n: Int n: Int }", Some(&[("T.n", 1)])),
            (
                "directive @input on OBJECT type T { n: Int n: Int }",
                Some(&[("T.n", 1)]),
            ),
            (
                "union U = | type | A type T { n: Int n: Int }",
                Some(&[("T.n", 1)]),
            ),
            // Headers.
            (
                "type T implements & type & B @key(fields: \"id\") { n: Int n: Int }",
                Some(&[("T.n", 1)]),
            ),
            (
                "interface type { type: input type: enum }",
                Some(&[("type.type", 1)]),
            ),
            // Members.
            (
                "input I { n: O = {n: [1, 2]} @d(n: 1) @e n: F = -1.5e+3 s: S = \"n\" b: B = true }",
                Some(&[("I.n", 1)]),
            ),
            (
                "type T { a(n: Int = 1, n: Int): Int! \"n\" b: Int # n: Int\n }",
                Some(&[]),
            ),
            (
                "enum E { \"\"\"\"\"\" A @deprecated \"\" A }",
                Some(&[("E.A", 1)]),
            ),
            (
                "type T { \"\"\" \\\"\"\" n: Int \" \"\"\" n: Int \"a\\\"é\" n: Int }",
                Some(&[("T.n", 1)]),
            ),
            // Not judged.
            ("schema { query: Q query: Q }", Some(&[])),
            (
                "query type($a: [Int] = [1]) { n n ...F } { n n } fragment F on T { n n }",
                Some(&[]),
            ),
            // Not certain.
            ("type", None),
            ("type {", None),
            ("type T {", None),
            ("type T { n }", None),
            ("type T { n: }", None),
            ("type T { n: Int = }", None),
            ("type T { n: Int = $a }", None),
            ("type T { ...F }", None),
            ("type T { \"a\" }", None),
            ("type T = A", None),
            ("enum E { A: Int }", None),
            ("enum E { A(a: Int) }", None),
            ("}", None),
            ("{ a(b: [1) }", None),
            ("query (", None),
            ("\"", None),
            ("\"\\", None),
            ("\"a\n\"", None),
            ("\"a\\\n\"", None),
            ("\"\"\" \\\"\"\"", None),
            ("<% a %>", None),
            ("é", None),
        ];
        for (text, want) in cases {
            let got = repeats(text).map(|all| {
                let mut all: Vec<_> = all
                    .into_iter()
                    .map(|((block, name), n)| (format!("{block}.{name}"), n))
                    .collect();
                all.sort();
                all
            });
            let want = want.map(|w| w.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect());
            assert_eq!(got, want, "{text:?}");
        }
    }
}
