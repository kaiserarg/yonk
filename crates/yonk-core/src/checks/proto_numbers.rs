//! One Protocol Buffers field number given to two fields, one by each side
//! (bead yonk-ef9ju).
//!
//! Two pull requests that each take the next free number of a message, at
//! different places of it, merge without a conflict in git, and protoc then
//! rejects the file. The same goes for two values of an enum without
//! `allow_alias`, and for a number one side uses and the other `reserved`.
//!
//! The rule: in one message or enum of the merged file, two fields with
//! different names have one number, one side alone added the first and the
//! other side alone added the second; or a field one side alone added has a
//! number only the other side reserved. A number that clashes in base, ours or
//! theirs already is left alone. Each is one
//! [`FindingKind::DuplicateDefinition`].
//!
//! Yonk has no `.proto` grammar, so a small scanner reads the messages and
//! enums. It gives up on the whole file rather than guess: any statement it
//! doesn't know, conflict markers and template lines yield no findings. Only
//! `.proto` files whose merged text is none of the input versions are read,
//! and the inputs only when the merged file has a clash.
//!
//! Not reported: one field name that both sides added twice, fields of an
//! `extend` block, a number inside an `extensions` range, and a message that
//! one side renamed.

use super::{has_extension, FileVersions, Finding, FindingKind, MAX_FILE_BYTES};
use std::collections::BTreeMap;

/// Deepest nesting of blocks read; a deeper file is not checked.
const MAX_DEPTH: usize = 64;

/// Longest path of a scope (`M.Nested`), in bytes; a file with a longer one is
/// not checked. Every finding repeats the path of its scope.
const MAX_PATH_BYTES: usize = 1_000;

/// Most bytes in the paths of all scopes of one version; a file with more is
/// not checked. Each scope holds a copy of the names around it, so without a
/// cap many messages nested in one with a long name could use up the memory.
const MAX_TOTAL_PATH_BYTES: usize = 1_000_000;

/// Most clashing numbers looked into in one merged file; one with more is not
/// checked, as each costs a pass over the fields of its scope.
const MAX_CLASHES: usize = 100;

/// Report each number that only the merged version of a `.proto` file gives
/// out twice.
pub(super) fn reused_numbers(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        if has_extension(f.path, &["proto"]) {
            // `None`: some version can't be read with certainty.
            let _ = check_file(f, out);
        }
    }
}

fn check_file(f: &FileVersions, out: &mut Vec<Finding>) -> Option<()> {
    let inputs = [f.base, f.ours, f.theirs];
    if f.merged.is_empty()
        || inputs.contains(&f.merged)
        || f.ours == f.base
        || f.theirs == f.base
        || f.merged.len() > MAX_FILE_BYTES
        || inputs.iter().any(|s| s.len() > MAX_FILE_BYTES)
    {
        return None;
    }
    let merged = scan(f.merged)?;
    let clashes: Vec<(&String, &Scope, i64)> = merged
        .iter()
        .flat_map(|(path, s)| s.clashes().into_iter().map(move |n| (path, s, n)))
        .take(MAX_CLASHES + 1)
        .collect();
    if clashes.is_empty() || clashes.len() > MAX_CLASHES {
        return None;
    }
    let [base, ours, theirs] = [scan(f.base)?, scan(f.ours)?, scan(f.theirs)?];
    let none = Scope::default();
    for (path, m, n) in clashes {
        let [b, o, t] = [&base, &ours, &theirs].map(|v| v.get(path).unwrap_or(&none));
        let unsure = |s: &Scope| s.ambiguous || s.clashes_on(n);
        if m.ambiguous || [b, o, t].into_iter().any(unsure) {
            continue;
        }
        if let Some((symbol, message)) = clash(path, n, m, b, o, t) {
            out.push(Finding {
                path: Some(f.path.to_owned()),
                kind: FindingKind::DuplicateDefinition,
                symbol,
                side: None,
                message,
            });
        }
    }
    Some(())
}

/// The symbol and message for number `n`, which clashes in the merged scope
/// `m` and in none of its versions `b`, `o` and `t`, when each side did half.
fn clash(
    path: &str,
    n: i64,
    m: &Scope,
    b: &Scope,
    o: &Scope,
    t: &Scope,
) -> Option<(String, String)> {
    let added =
        |name: &str, x: &Scope, y: &Scope| x.has(name, n) && !y.has(name, n) && !b.has(name, n);
    let names: Vec<&str> = m.named(n).collect();
    let kind = if m.is_enum { "value" } else { "field" };
    if let [first, second] = names[..] {
        let split = |x, y| added(first, x, y) && added(second, y, x);
        let alias = [m, b, o, t].iter().any(|s| s.alias);
        if first != second && !alias && (split(o, t) || split(t, o)) {
            let why = if m.is_enum {
                "protoc rejects that without `allow_alias`"
            } else {
                "protoc rejects that, and a wire format can't undo it"
            };
            return Some((
                format!("{path}.{second}"),
                format!(
                    "both sides gave a {kind} of `{path}` the number {n} \
                     (`{first}` and `{second}`); {why}"
                ),
            ));
        }
    }
    let [name] = names[..] else {
        return None;
    };
    let reserved = |x: &Scope, y: &Scope| added(name, x, y) && y.reserves(n) && !x.reserves(n);
    if !m.reserves(n) || b.reserves(n) || !(reserved(o, t) || reserved(t, o)) {
        return None;
    }
    Some((
        format!("{path}.{name}"),
        format!(
            "one side gave the {kind} `{name}` of `{path}` the number {n}, \
             which the other side made `reserved`; protoc rejects that"
        ),
    ))
}

/// The numbers of one message (with its oneofs) or enum.
#[derive(Debug, Default)]
struct Scope<'a> {
    /// The fields or enum values, in file order.
    fields: Vec<(&'a str, i64)>,
    /// The `reserved` ranges, ends included; sorted and disjoint after [`scan`].
    reserved: Vec<(i64, i64)>,
    is_enum: bool,
    /// Whether it mentions `allow_alias`.
    alias: bool,
    /// Whether the file defines this path twice.
    ambiguous: bool,
}

impl<'a> Scope<'a> {
    fn has(&self, name: &str, n: i64) -> bool {
        self.fields.contains(&(name, n))
    }

    /// The names of the fields with number `n`.
    fn named(&self, n: i64) -> impl Iterator<Item = &'a str> + '_ {
        self.fields.iter().filter(move |f| f.1 == n).map(|f| f.0)
    }

    fn reserves(&self, n: i64) -> bool {
        let after = self.reserved.partition_point(|(low, _)| *low <= n);
        after
            .checked_sub(1)
            .and_then(|i| self.reserved.get(i))
            .is_some_and(|(_, high)| n <= *high)
    }

    fn clashes_on(&self, n: i64) -> bool {
        match self.named(n).take(2).count() {
            0 => false,
            1 => self.reserves(n),
            _ => true,
        }
    }

    /// Every number two fields have, or a field and a reserved range.
    fn clashes(&self) -> Vec<i64> {
        let mut numbers: Vec<i64> = self.fields.iter().map(|f| f.1).collect();
        numbers.sort_unstable();
        let mut found: Vec<i64> = numbers
            .windows(2)
            .filter(|w| w[0] == w[1])
            .map(|w| w[0])
            .chain(numbers.iter().copied().filter(|n| self.reserves(*n)))
            .collect();
        found.sort_unstable();
        found.dedup();
        found
    }

    fn sort_reserved(&mut self) {
        self.reserved.sort_unstable();
        self.reserved.dedup_by(|next, kept| {
            let overlap = next.0 <= kept.1;
            if overlap {
                kept.1 = kept.1.max(next.1);
            }
            overlap
        });
    }
}

// ---------------------------------------------------------------------------
// Scanner

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Token<'a> {
    /// An identifier, a keyword or a number.
    Word(&'a str),
    Str,
    Punct(u8),
}

/// The tokens of `text`, without comments.
fn tokens(text: &str) -> Option<Vec<Token<'_>>> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while let Some(&c) = b.get(i) {
        let start = i;
        i += 1;
        match c {
            b' ' | b'\t' | b'\r' | b'\n' | 0x0b | 0x0c => {}
            b'/' if b.get(i) == Some(&b'/') => {
                let rest = b.get(i..)?;
                i += rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len());
            }
            b'/' if b.get(i) == Some(&b'*') => {
                i += 1;
                i += text.get(i..)?.find("*/")? + 2;
            }
            b'"' | b'\'' => {
                loop {
                    let next = *b.get(i)?;
                    i += 1;
                    match next {
                        b'\n' => return None,
                        b'\\' => {
                            if *b.get(i)? == b'\n' {
                                return None;
                            }
                            i += 1;
                        }
                        _ if next == c => break,
                        _ => {}
                    }
                }
                out.push(Token::Str);
            }
            b'{' | b'}' | b'[' | b']' | b'(' | b')' | b'<' | b'>' | b';' | b'=' | b',' | b'.'
            | b':' | b'-' | b'+' | b'/' => out.push(Token::Punct(c)),
            _ if is_word(c) => {
                while b.get(i).copied().is_some_and(is_word) {
                    i += 1;
                }
                out.push(Token::Word(text.get(start..i)?));
            }
            _ => return None,
        }
    }
    Some(out)
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Block {
    Message,
    /// Its fields are the enclosing message's.
    Oneof,
    Enum,
}

/// The messages and enums of `text` by their path (`M.Nested`); `None` when it
/// can't be read with certainty.
fn scan(text: &str) -> Option<BTreeMap<String, Scope<'_>>> {
    if text
        .lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
    {
        return None;
    }
    let mut p = Scanner {
        tokens: tokens(text.strip_prefix('\u{feff}').unwrap_or(text))?,
        at: 0,
        open: Vec::new(),
        path_bytes: 0,
        scopes: BTreeMap::new(),
    };
    while p.peek().is_some() {
        p.statement()?;
    }
    if !p.open.is_empty() {
        return None;
    }
    p.scopes.values_mut().for_each(Scope::sort_reserved);
    Some(p.scopes)
}

struct Scanner<'a> {
    tokens: Vec<Token<'a>>,
    at: usize,
    /// The blocks around the cursor, each with the path of its scope.
    open: Vec<(Block, String)>,
    /// The length of all paths built so far.
    path_bytes: usize,
    scopes: BTreeMap<String, Scope<'a>>,
}

impl<'a> Scanner<'a> {
    fn peek(&self) -> Option<Token<'a>> {
        self.tokens.get(self.at).copied()
    }

    fn next(&mut self) -> Option<Token<'a>> {
        let token = self.peek()?;
        self.at += 1;
        Some(token)
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.peek() == Some(Token::Punct(c));
        self.at += usize::from(found);
        found
    }

    fn expect(&mut self, c: u8) -> Option<()> {
        self.eat(c).then_some(())
    }

    fn name(&mut self) -> Option<&'a str> {
        match self.next()? {
            Token::Word(w) if !w.starts_with(|c: char| c.is_ascii_digit()) => Some(w),
            _ => None,
        }
    }

    /// `2`, `0x2` or `02`, after a `-` when `signed`.
    fn int(&mut self, signed: bool) -> Option<i64> {
        let negative = signed && self.eat(b'-');
        let Token::Word(w) = self.next()? else {
            return None;
        };
        let n = if let Some(hex) = w.strip_prefix("0x").or_else(|| w.strip_prefix("0X")) {
            i64::from_str_radix(hex, 16)
        } else if w.len() > 1 && w.starts_with('0') {
            i64::from_str_radix(w, 8)
        } else {
            w.parse()
        }
        .ok()?;
        Some(if negative { -n } else { n })
    }

    /// The scope the cursor is in.
    fn scope(&mut self) -> Option<&mut Scope<'a>> {
        self.scopes.get_mut(&self.open.last()?.1)
    }

    /// Read one statement, or the start or end of a block.
    fn statement(&mut self) -> Option<()> {
        if self.eat(b';') {
            return Some(());
        }
        if self.eat(b'}') {
            return self.open.pop().map(|_| ());
        }
        let word = match self.peek()? {
            Token::Word(w) => w,
            Token::Punct(b'.') => "", // a field of type `.a.B`
            _ => return None,
        };
        let block = self.open.last().map(|(block, _)| *block);
        match (block, word) {
            (None, "syntax" | "edition" | "import" | "package" | "option")
            | (Some(Block::Message), "option" | "extensions")
            | (Some(Block::Oneof), "option") => self.skip_statement(),
            (None | Some(Block::Message), "message") => self.definition(Block::Message),
            (None | Some(Block::Message), "enum") => self.definition(Block::Enum),
            (None, "service") | (None | Some(Block::Message), "extend") => {
                self.at += 1;
                self.type_name()?;
                self.expect(b'{')?;
                self.skip_to(b'}')
            }
            (None, _) => None,
            (Some(Block::Message), "oneof") => {
                self.at += 1;
                self.name()?;
                self.expect(b'{')?;
                let path = self.open.last()?.1.clone();
                self.open.push((Block::Oneof, path));
                Some(())
            }
            (Some(Block::Message | Block::Enum), "reserved") => self.reserved(block?),
            (Some(Block::Enum), "option") => {
                if self.tokens.get(self.at + 1) == Some(&Token::Word("allow_alias")) {
                    self.scope()?.alias = true;
                }
                self.skip_statement()
            }
            (Some(Block::Enum), _) => {
                let name = self.name()?;
                self.expect(b'=')?;
                let n = self.int(true)?;
                self.field_options()?;
                self.expect(b';')?;
                self.scope()?.fields.push((name, n));
                Some(())
            }
            (Some(Block::Message | Block::Oneof), _) => self.field(),
        }
    }

    /// `message Name {` or `enum Name {`.
    fn definition(&mut self, block: Block) -> Option<()> {
        self.at += 1;
        let name = self.name()?;
        self.expect(b'{')?;
        self.enter(block, name)
    }

    /// Open the scope `name`, whose `{` was just read.
    fn enter(&mut self, block: Block, name: &str) -> Option<()> {
        if self.open.len() >= MAX_DEPTH {
            return None;
        }
        let outer = self.open.last().map(|(_, path)| path.as_str());
        // Checked before the path is built.
        let len = outer.map_or(0, |o| o.len() + 1) + name.len();
        self.path_bytes += len;
        if len > MAX_PATH_BYTES || self.path_bytes > MAX_TOTAL_PATH_BYTES {
            return None;
        }
        let path = match outer {
            Some(outer) => format!("{outer}.{name}"),
            None => name.to_owned(),
        };
        match self.scopes.get_mut(&path) {
            Some(scope) => scope.ambiguous = true,
            None => {
                let scope = Scope {
                    is_enum: block == Block::Enum,
                    ..Scope::default()
                };
                self.scopes.insert(path.clone(), scope);
            }
        }
        self.open.push((block, path));
        Some(())
    }

    /// `[label] type name = 1 [options];` or `[label] group Name = 1 {`.
    fn field(&mut self) -> Option<()> {
        if let Some(Token::Word("optional" | "required" | "repeated")) = self.peek() {
            self.at += 1;
        }
        let is_group = self.peek() == Some(Token::Word("group"));
        if self.peek() == Some(Token::Word("map"))
            && self.tokens.get(self.at + 1) == Some(&Token::Punct(b'<'))
        {
            self.at += 2;
            self.type_name()?;
            self.expect(b',')?;
            self.type_name()?;
            self.expect(b'>')?;
        } else {
            self.type_name()?;
        }
        let name = self.name()?;
        self.expect(b'=')?;
        let n = self.int(false)?;
        self.field_options()?;
        self.scope()?.fields.push((name, n));
        if is_group && self.eat(b'{') {
            return self.enter(Block::Message, name);
        }
        self.expect(b';')
    }

    /// `a`, `a.b` or `.a.b`.
    fn type_name(&mut self) -> Option<()> {
        self.eat(b'.');
        self.name()?;
        while self.eat(b'.') {
            self.name()?;
        }
        Some(())
    }

    fn field_options(&mut self) -> Option<()> {
        if self.eat(b'[') {
            self.skip_to(b']')?;
        }
        Some(())
    }

    /// `reserved 2, 4 to 6, 9 to max;`. Reserved names are skipped.
    fn reserved(&mut self, block: Block) -> Option<()> {
        self.at += 1;
        let signed = block == Block::Enum;
        match self.peek()? {
            Token::Str => return self.skip_statement(),
            Token::Word(w) if !w.starts_with(|c: char| c.is_ascii_digit()) => {
                return self.skip_statement();
            }
            _ => {}
        }
        loop {
            let low = self.int(signed)?;
            let mut high = low;
            if self.peek() == Some(Token::Word("to")) {
                self.at += 1;
                high = if self.peek() == Some(Token::Word("max")) {
                    self.at += 1;
                    i64::MAX
                } else {
                    self.int(signed)?
                };
            }
            if high < low {
                return None;
            }
            self.scope()?.reserved.push((low, high));
            if !self.eat(b',') {
                return self.expect(b';');
            }
        }
    }

    /// Skip past the next `;` outside brackets.
    fn skip_statement(&mut self) -> Option<()> {
        self.skip_to(b';')
    }

    /// Skip past the next `end` outside the brackets opened on the way.
    fn skip_to(&mut self, end: u8) -> Option<()> {
        let mut closers = Vec::new();
        loop {
            let Token::Punct(c) = self.next()? else {
                continue;
            };
            if closers.is_empty() && c == end {
                return Some(());
            }
            match c {
                b'{' => closers.push(b'}'),
                b'[' => closers.push(b']'),
                b'(' => closers.push(b')'),
                b'}' | b']' | b')' if closers.pop() != Some(c) => return None,
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `path: name=number ... | low-high ...` of every scope.
    fn read(text: &str) -> Option<Vec<String>> {
        let scopes = scan(text)?;
        let show = |(path, s): (&String, &Scope)| {
            let mut line = format!("{path}:");
            for (name, n) in &s.fields {
                line.push_str(&format!(" {name}={n}"));
            }
            for (low, high) in &s.reserved {
                line.push_str(&format!(" {low}..{high}"));
            }
            line
        };
        Some(scopes.iter().map(show).collect())
    }

    #[test]
    fn scopes_and_their_numbers() {
        let cases: &[(&str, &[&str])] = &[
            ("", &[]),
            (
                "\u{feff}edition = \"2023\"; package a.b; import public 'x';;",
                &[],
            ),
            (
                "option (a.b) = { c: [1, 2]; d <e: -1.5e+3> }; message M {}",
                &["M:"],
            ),
            (
                "message M { .a.B b = 0x10 [(x) = {y: 1}, z = \";\"]; map<string, .a.B> m = 010; }",
                &["M: b=16 m=8"],
            ),
            (
                "message M { oneof o { option x = 1; string a = 1; group G = 2 { int32 b = 2; } } \
                 repeated group H = 3 { } enum E { A = 0; B = -1 [d = 1]; } message N {} }",
                &["M: a=1 G=2 H=3", "M.E: A=0 B=-1", "M.G: b=2", "M.H:", "M.N:"],
            ),
            (
                "message M { reserved 9, 2, 4 to 6, 5 to 7; reserved \"a\", 'b'; reserved c, d; \
                 extensions 100 to max [declaration = { number: 1 }]; }",
                &["M: 2..2 4..7 9..9"],
            ),
            ("enum E { reserved -3 to -1, 5; A = 0; }", &["E: A=0 -3..-1 5..5"]),
            (
                "service S { rpc A (B) returns (stream C) { option x = 1; } } extend .a.B { int32 c = 2; }",
                &[],
            ),
            (
                "message M { // int32 a = 1;\n /* int32 b = 2; */ int32 c = 3; }",
                &["M: c=3"],
            ),
        ];
        for (text, want) in cases {
            let want = want.iter().map(|s| (*s).to_owned()).collect();
            assert_eq!(read(text), Some(want), "{text:?}");
        }
    }

    #[test]
    fn unreadable_text() {
        let cases = [
            "message M {",
            "message M { } }",
            "message M { int32 a = 1 }",
            "message M { int32 a int32 b = 1; }",
            "message M { a = 1; }",
            "message M { int32 a = -1; }",
            "message M { int32 a = 1.5; }",
            "message M { int32 a = 09; }",
            "message M { int32 a = 0x; }",
            "message M { int32 a = 99999999999999999999; }",
            "message M { int32 a = 1 [x = (]; }",
            "message M { int32 a = 1 { } }",
            "message M { reserved 5 to 2; }",
            "message M { reserved 5 6; }",
            "message M { {{ x }} }",
            "message M { oneof o { reserved 2; } }",
            "enum E { int32 a = 1; }",
            "int32 a = 1;",
            "option a = \"b",
            "option a = \"b\n\";",
            "option a = \"b\\",
            "/* a",
            "/*",
            "\u{e9}",
            "# a",
            "/*\n<<<<<<< ours\n*/",
            "/*\n>>>>>>> theirs\n*/",
        ];
        for text in cases {
            assert_eq!(read(text), None, "{text:?}");
        }
    }

    #[test]
    fn nesting_is_bounded() {
        let deep = |n: usize| "message M {".repeat(n) + &"}".repeat(n);
        assert_eq!(read(&deep(MAX_DEPTH)).map(|s| s.len()), Some(MAX_DEPTH));
        assert_eq!(read(&deep(MAX_DEPTH + 1)), None);
        assert_eq!(read(&deep(50_000)), None);
    }

    /// A message with a name of `name` bytes around `nested` small ones.
    fn long_paths(name: usize, nested: usize) -> String {
        let inner: String = (0..nested)
            .map(|i| format!("message N{i:05} {{}}\n"))
            .collect();
        format!("message {} {{\n{inner}}}\n", "M".repeat(name))
    }

    #[test]
    fn the_length_of_paths_is_bounded() {
        let scopes = |name, nested| scan(&long_paths(name, nested)).map(|s| s.len());
        // Hundreds of megabytes to gigabytes of paths, from under 1 MB of text.
        assert_eq!(scopes(500_000, 24_000), None);
        assert_eq!(scopes(MAX_PATH_BYTES - 7, 40_000), None);
        // One path: `.N00000` is 7 bytes.
        assert_eq!(scopes(MAX_PATH_BYTES - 7, 1), Some(2));
        assert_eq!(scopes(MAX_PATH_BYTES - 6, 1), None);
        // All paths: 993 bytes for the outer one, 1,000 for each nested one.
        let fits = (MAX_TOTAL_PATH_BYTES - (MAX_PATH_BYTES - 7)) / MAX_PATH_BYTES;
        assert_eq!(scopes(MAX_PATH_BYTES - 7, fits), Some(fits + 1));
        assert_eq!(scopes(MAX_PATH_BYTES - 7, fits + 1), None);
    }

    #[test]
    fn a_file_with_too_many_clashes_is_not_checked() {
        let findings = |n: usize| {
            let side = |name: &str| -> String {
                (1..=n)
                    .map(|i| format!("int32 {name}{i} = {i};\n"))
                    .collect()
            };
            let text = |body: &str| format!("message M {{\n{body}}}\n");
            let (a, b) = (side("a"), side("b"));
            let mut out = Vec::new();
            let file = FileVersions {
                path: "m.proto",
                base: &text(""),
                ours: &text(&a),
                theirs: &text(&b),
                merged: &text(&format!("{a}{b}")),
            };
            reused_numbers(&[file], &mut out);
            out.len()
        };
        assert_eq!(findings(MAX_CLASHES), MAX_CLASHES);
        assert_eq!(findings(MAX_CLASHES + 1), 0);
    }
}
