//! A key both sides added to one JSON or YAML mapping (bead yonk-1lp83.43).
//!
//! Two pull requests that add the same key at different places of a mapping
//! merge without a conflict in git, and the file then holds the key twice.
//! Most parsers silently drop one of the values, and GitHub Actions rejects
//! the workflow. GitHub's merge button uses git's merge, so the check looks
//! for it whatever the merge driver does.
//!
//! The rule: a key the merged file has more than once in one mapping, at a
//! path (`root.n`; list items and documents don't count in it) where none of
//! base, ours and theirs repeats a key, is one
//! [`FindingKind::DuplicateDefinition`] with the path as the symbol. Equal
//! values count too, since strict parsers reject those as well. Only `.json`,
//! `.jsonc`, `.yaml` and `.yml` files are looked at, by path before any text
//! is read, and only when the merged text is none of the input versions.
//!
//! Both formats are read by small scanners that give up on a whole file
//! rather than guess: a version with conflict markers, invalid JSON, or YAML
//! with tab indentation, `? ` keys, directives, `...`, template lines or a
//! quoted scalar over several lines yields no findings, and neither does one
//! that repeats more than [`MAX_REPEATS`] keys. JSON may have comments and
//! trailing commas. Not reported: YAML merge keys (`<<`), npm's comment
//! key `//`, and keys repeated inside a YAML flow collection (`{a: 1, a: 2}`),
//! which is skipped.

use super::{has_extension, FileVersions, Finding, FindingKind, MAX_FILE_BYTES};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// Deepest JSON nesting read; a deeper file is not checked.
const MAX_DEPTH: usize = 128;

/// Most repeated keys read in one version; a file with more is not checked.
/// Each one holds a copy of its whole path, so without a cap a file with a
/// huge parent key could use up the memory.
const MAX_REPEATS: usize = 100;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Format {
    Json,
    Yaml,
}

/// The format of the file at `path`; `None` when this check has no use for it.
fn format_of(path: &str) -> Option<Format> {
    if has_extension(path, &["json", "jsonc"]) {
        Some(Format::Json)
    } else if has_extension(path, &["yaml", "yml"]) {
        Some(Format::Yaml)
    } else {
        None
    }
}

/// Report each key that only the merged version of a file repeats.
pub(super) fn repeated_keys(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        if let Some(format) = format_of(f.path) {
            check_file(f, format, out);
        }
    }
}

fn check_file(f: &FileVersions, format: Format, out: &mut Vec<Finding>) {
    let inputs = [f.base, f.ours, f.theirs];
    if f.merged.is_empty()
        || inputs.contains(&f.merged)
        || f.merged.len() > MAX_FILE_BYTES
        || inputs.iter().any(|s| s.len() > MAX_FILE_BYTES)
    {
        return;
    }
    let Some(merged) = scan(format, f.merged).filter(|r| !r.is_empty()) else {
        return;
    };
    let mut before: HashSet<String> = HashSet::new();
    for text in inputs {
        let Some(repeats) = scan(format, text) else {
            return;
        };
        before.extend(repeats.into_iter().map(|r| r.path));
    }
    for r in merged.iter().filter(|r| !before.contains(&r.path)) {
        let symbol = printable(&r.path);
        out.push(Finding {
            path: Some(f.path.to_owned()),
            kind: FindingKind::DuplicateDefinition,
            message: format!(
                "the merged file has the key `{symbol}` {} times in one mapping (lines {}); \
                 most parsers keep only one value",
                r.lines.len(),
                list(&r.lines),
            ),
            symbol,
            side: None,
        });
    }
}

/// `path` with its keys joined by `.`. A decoded key may hold a newline or an
/// escape sequence, which must not reach a terminal or a CI log.
fn printable(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        match c {
            '\0' => out.push('.'),
            c if c.is_control() => out.extend(c.escape_default()),
            c => out.push(c),
        }
    }
    out
}

/// `2 and 7`, `2, 7 and 9`.
fn list(lines: &[usize]) -> String {
    let mut out = String::new();
    for (i, line) in lines.iter().enumerate() {
        if i > 0 {
            out.push_str(if i + 1 == lines.len() { " and " } else { ", " });
        }
        out.push_str(&line.to_string());
    }
    out
}

/// A key that one mapping has more than once.
#[derive(Debug, PartialEq, Eq)]
struct Repeat {
    /// The keys down to it, joined by NULs.
    path: String,
    /// The line of every copy, from 1.
    lines: Vec<usize>,
}

/// The keys of one mapping: the line of the first copy and, once there is a
/// second, the index of its [`Repeat`].
#[derive(Default)]
struct Keys<'a>(HashMap<Cow<'a, str>, (usize, Option<usize>)>);

impl<'a> Keys<'a> {
    /// Add `key`, on `line`; `parents` are the keys the mapping is under.
    /// `None` when that makes more than [`MAX_REPEATS`] repeated keys.
    fn add<'p>(
        &mut self,
        key: Cow<'a, str>,
        line: usize,
        parents: impl Iterator<Item = &'p str>,
        repeats: &mut Vec<Repeat>,
    ) -> Option<()> {
        let Some((first, repeat)) = self.0.get_mut(&key) else {
            self.0.insert(key, (line, None));
            return Some(());
        };
        if let Some(r) = repeat.and_then(|i| repeats.get_mut(i)) {
            r.lines.push(line);
            return Some(());
        }
        if repeats.len() >= MAX_REPEATS {
            return None;
        }
        let mut path = String::new();
        for parent in parents {
            path.push_str(parent);
            path.push('\0');
        }
        path.push_str(&key);
        *repeat = Some(repeats.len());
        repeats.push(Repeat {
            path,
            lines: vec![*first, line],
        });
        Some(())
    }
}

/// The keys `text` repeats; `None` when it can't be read.
fn scan(format: Format, text: &str) -> Option<Vec<Repeat>> {
    // First: the YAML scanner would take `<<<<<<< a: b` for a key.
    if text
        .lines()
        .any(|l| l.starts_with("<<<<<<<") || l.starts_with(">>>>>>>"))
    {
        return None;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    match format {
        Format::Json => scan_json(text),
        Format::Yaml => scan_yaml(text),
    }
}

// ---------------------------------------------------------------------------
// JSON

fn scan_json(text: &str) -> Option<Vec<Repeat>> {
    let mut p = Json {
        s: text,
        b: text.as_bytes(),
        i: 0,
        line: 1,
        counted: 0,
        path: Vec::new(),
        repeats: Vec::new(),
    };
    p.trivia()?;
    if p.i < p.b.len() {
        p.value(0)?;
        p.trivia()?;
    }
    (p.i == p.b.len()).then_some(p.repeats)
}

struct Json<'a> {
    s: &'a str,
    b: &'a [u8],
    i: usize,
    /// The line of byte `counted`.
    line: usize,
    counted: usize,
    /// The keys the value at the cursor is under.
    path: Vec<Cow<'a, str>>,
    repeats: Vec<Repeat>,
}

impl<'a> Json<'a> {
    /// Skip whitespace and comments; `None` on an unterminated comment.
    fn trivia(&mut self) -> Option<()> {
        loop {
            match self.b.get(self.i) {
                Some(b' ' | b'\t' | b'\n' | b'\r') => self.i += 1,
                Some(b'/') => {
                    let rest = self.s.get(self.i + 2..)?;
                    match self.b.get(self.i + 1)? {
                        b'/' => self.i += 2 + rest.find('\n').unwrap_or(rest.len()),
                        b'*' => self.i += 2 + rest.find("*/")? + 2,
                        _ => return None,
                    }
                }
                _ => return Some(()),
            }
        }
    }

    fn eat(&mut self, c: u8) -> bool {
        let found = self.b.get(self.i) == Some(&c);
        self.i += usize::from(found);
        found
    }

    /// The line of the cursor, which only moves forward between calls.
    fn line(&mut self) -> usize {
        let passed = self.b.get(self.counted..self.i).unwrap_or_default();
        self.line += passed.iter().filter(|c| **c == b'\n').count();
        self.counted = self.i;
        self.line
    }

    /// Read the value at the cursor (no leading trivia).
    fn value(&mut self, depth: usize) -> Option<()> {
        if depth > MAX_DEPTH {
            return None;
        }
        match *self.b.get(self.i)? {
            b'{' => {
                self.i += 1;
                let mut keys = Keys::default();
                self.items(b'}', |p| {
                    let line = p.line();
                    let key = p.key()?;
                    p.trivia()?;
                    if !p.eat(b':') {
                        return None;
                    }
                    p.trivia()?;
                    if key != "//" {
                        let parents = p.path.iter().map(|k| &**k);
                        keys.add(key.clone(), line, parents, &mut p.repeats)?;
                    }
                    p.path.push(key);
                    p.value(depth + 1)?;
                    p.path.pop();
                    Some(())
                })
            }
            b'[' => {
                self.i += 1;
                self.items(b']', |p| p.value(depth + 1))
            }
            b'"' => self.string().map(|_| ()),
            _ => self.literal(),
        }
    }

    /// Comma-separated items up to `close`, each read by `item`.
    fn items(&mut self, close: u8, mut item: impl FnMut(&mut Self) -> Option<()>) -> Option<()> {
        loop {
            self.trivia()?;
            if self.eat(close) {
                return Some(());
            }
            item(self)?;
            self.trivia()?;
            if !self.eat(b',') {
                return self.eat(close).then_some(());
            }
        }
    }

    fn key(&mut self) -> Option<Cow<'a, str>> {
        let token = self.string()?;
        if token.contains('\\') {
            return serde_json::from_str(token).ok().map(Cow::Owned);
        }
        token.get(1..token.len() - 1).map(Cow::Borrowed)
    }

    /// A string token, quotes included.
    fn string(&mut self) -> Option<&'a str> {
        let start = self.i;
        if !self.eat(b'"') {
            return None;
        }
        loop {
            match *self.b.get(self.i)? {
                b'"' => {
                    self.i += 1;
                    return self.s.get(start..self.i);
                }
                b'\\' => self.i += 2,
                c if c < 0x20 => return None,
                _ => self.i += 1,
            }
        }
    }

    /// A number, `true`, `false` or `null`.
    fn literal(&mut self) -> Option<()> {
        let rest = self.s.get(self.i..)?;
        let end = rest
            .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '+' | '.')))
            .unwrap_or(rest.len());
        let token = rest.get(..end)?;
        self.i += end;
        (matches!(token, "true" | "false" | "null") || is_number(token)).then_some(())
    }
}

/// Whether `token` looks like a decimal number.
fn is_number(token: &str) -> bool {
    let t = token.strip_prefix('-').unwrap_or(token);
    t.starts_with(|c: char| c.is_ascii_digit())
        && t.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'.' | b'e' | b'E' | b'+' | b'-'))
}

// ---------------------------------------------------------------------------
// YAML

/// A block mapping open at some line.
struct Frame<'a> {
    indent: usize,
    /// The key read last: what a deeper mapping is the value of.
    last_key: Cow<'a, str>,
    keys: Keys<'a>,
}

fn scan_yaml(text: &str) -> Option<Vec<Repeat>> {
    let mut repeats = Vec::new();
    let mut stack: Vec<Frame> = Vec::new();
    // Lines indented deeper than this are the text of a block scalar.
    let mut block: Option<usize> = None;
    // Open brackets of a flow collection that spans lines.
    let mut flow = 0;
    for (i, l) in text.lines().enumerate() {
        let l = l.trim_end();
        let mut s = l.trim_start_matches(' ');
        if let Some(limit) = block {
            if s.is_empty() || l.len() - s.len() > limit {
                continue;
            }
            block = None;
        }
        if flow > 0 {
            flow = flow_depth(l, flow)?;
            continue;
        }
        if is_trivia(l) {
            continue;
        }
        if let Some(rest) = l.strip_prefix("---") {
            if rest.is_empty() || rest.starts_with([' ', '\t']) {
                if !is_trivia(rest) {
                    return None;
                }
                stack.clear();
                continue;
            }
        }
        if l.starts_with("...") || l.starts_with('%') {
            return None;
        }
        // Each list item is a value of its own: close the mappings inside
        // the item before it.
        let mut dash = None;
        while let Some(rest) = s.strip_prefix('-') {
            if !(rest.is_empty() || rest.starts_with([' ', '\t'])) {
                break;
            }
            let col = l.len() - s.len();
            if dash.is_none() {
                close(&mut stack, col);
            }
            dash = Some(col);
            s = rest.trim_start_matches(' ');
        }
        if s.starts_with('\t')
            || s == "?"
            || s.starts_with("? ")
            || ["{{", "{%", "<%"].iter().any(|t| s.starts_with(t))
        {
            return None;
        }
        if is_trivia(s) {
            continue;
        }
        let col = l.len() - s.len();
        close(&mut stack, col);
        let (key, value) = split_key(without_properties(s))?;
        let is_key = key.is_some();
        if let Some(key) = key {
            if !stack.last().is_some_and(|f| f.indent == col) {
                stack.push(Frame {
                    indent: col,
                    last_key: Cow::Borrowed(""),
                    keys: Keys::default(),
                });
            }
            let (f, outer) = stack.split_last_mut()?;
            if key != "<<" {
                let parents = outer.iter().map(|f| &*f.last_key);
                f.keys.add(key.clone(), i + 1, parents, &mut repeats)?;
            }
            f.last_key = key;
        }
        let v = without_properties(value);
        if v.starts_with(['[', '{']) {
            flow = flow_depth(v, 0)?;
        } else if v.starts_with(['|', '>']) {
            // The text of `- |` may start in the column of the `|`.
            block = Some(if is_key { col } else { dash? });
        } else if v.starts_with(['"', '\'']) && !is_trivia(quoted(v)?.1) {
            return None;
        }
    }
    (flow == 0).then_some(repeats)
}

/// Whether `s` is blank or a comment.
fn is_trivia(s: &str) -> bool {
    let s = s.trim_start();
    s.is_empty() || s.starts_with('#')
}

/// Drop the mappings indented deeper than `col`: a line there ends them.
fn close(stack: &mut Vec<Frame>, col: usize) {
    while stack.last().is_some_and(|f| f.indent > col) {
        stack.pop();
    }
}

/// `s` after its anchor and tag (`&a !t value`).
fn without_properties(s: &str) -> &str {
    let mut s = s.trim_start();
    while s.starts_with(['&', '!']) {
        s = s
            .split_once(char::is_whitespace)
            .map_or("", |(_, rest)| rest.trim_start());
    }
    s
}

/// The key `s` starts with, if it does, and the value after it (else all of
/// `s`). `None` when a quote does not close.
fn split_key(s: &str) -> Option<(Option<Cow<'_, str>>, &str)> {
    let none = Some((None, s));
    if s.starts_with(['"', '\'']) {
        let (key, rest) = quoted(s)?;
        return match rest.trim_start().strip_prefix(':') {
            Some(v) if v.is_empty() || v.starts_with([' ', '\t']) => Some((Some(key), v)),
            _ => none,
        };
    }
    if s.starts_with(['[', '{', '|', '>']) {
        return none;
    }
    let mut prev = b' ';
    let mut bytes = s.bytes().enumerate().peekable();
    while let Some((i, c)) = bytes.next() {
        let spaced = |c: u8| matches!(c, b' ' | b'\t');
        if c == b'#' && spaced(prev) {
            return none;
        }
        if c == b':' && bytes.peek().map_or(true, |(_, next)| spaced(*next)) {
            let key = s.get(..i)?.trim_end();
            if key.is_empty() {
                return none;
            }
            return Some((Some(Cow::Borrowed(key)), s.get(i + 1..)?));
        }
        prev = c;
    }
    none
}

/// The text of the quoted scalar `s` starts with, and what follows it. `None`
/// when it does not close on the line. Text that would be no string without
/// the quotes keeps them: `"1"` and `1` are two keys.
fn quoted(s: &str) -> Option<(Cow<'_, str>, &str)> {
    let q = *s.as_bytes().first()?;
    let mut escaped = false;
    let mut bytes = s.bytes().enumerate().skip(1).peekable();
    let end = loop {
        let (i, c) = bytes.next()?;
        let doubled = q == b'\'' && c == q && bytes.peek().is_some_and(|(_, next)| *next == q);
        if doubled || (q == b'"' && c == b'\\') {
            escaped = true;
            bytes.next()?;
        } else if c == q {
            break i;
        }
    };
    let (token, inner) = (s.get(..=end)?, s.get(1..end)?);
    let text = if !escaped {
        let other = matches!(inner, "" | "~")
            || ["null", "true", "false"]
                .iter()
                .any(|w| inner.eq_ignore_ascii_case(w))
            || is_number(inner);
        Cow::Borrowed(if other { token } else { inner })
    } else if q == b'\'' {
        Cow::Owned(inner.replace("''", "'"))
    } else {
        // YAML has escapes JSON lacks; such a key stays as it is written.
        serde_json::from_str(token).map_or(Cow::Borrowed(token), Cow::Owned)
    };
    Some((text, s.get(end + 1..)?))
}

/// The brackets still open after `l`, a line of a flow collection that
/// starts with `depth` open. `None` when a quote does not close on the line.
fn flow_depth(l: &str, mut depth: usize) -> Option<usize> {
    let mut bytes = l.bytes();
    let mut prev = b' ';
    while let Some(c) = bytes.next() {
        match c {
            b'"' | b'\'' => loop {
                match bytes.next()? {
                    b'\\' if c == b'"' => {
                        bytes.next()?;
                    }
                    q if q == c => break,
                    _ => {}
                }
            },
            b'#' if prev.is_ascii_whitespace() => break,
            b'[' | b'{' => depth += 1,
            b']' | b'}' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            _ => {}
        }
        prev = c;
    }
    Some(depth)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_json_and_yaml_files_are_read() {
        for path in ["a.json", "x/tsconfig.JSON", "a.jsonc"] {
            assert_eq!(format_of(path), Some(Format::Json), "{path}");
        }
        for path in ["a.yaml", ".github/workflows/x.yml"] {
            assert_eq!(format_of(path), Some(Format::Yaml), "{path}");
        }
        for path in ["a.txt", "a.rs", "json", "yaml/a", "a.json.md", "a.toml", ""] {
            assert_eq!(format_of(path), None, "{path}");
        }
    }

    fn found(format: Format, text: &str) -> Option<Vec<(String, Vec<usize>)>> {
        let repeats = scan(format, text)?;
        Some(
            repeats
                .into_iter()
                .map(|r| (printable(&r.path), r.lines))
                .collect(),
        )
    }

    #[test]
    fn repeats_and_their_lines() {
        use Format::{Json, Yaml};
        type Case<'a> = (Format, &'a str, &'a [(&'a str, &'a [usize])]);
        let cases: &[Case] = &[
            (Json, "", &[]),
            (Json, " \n", &[]),
            (Json, "[1, {\"a\": 1}, {\"a\": 1}]", &[]),
            (
                Json,
                "{\"a\":1,\n\"a\":2,\n\n\"a\":3}",
                &[("a", &[1, 2, 4])],
            ),
            (Json, "\u{feff}{\"a\":1,\"\\u0061\":2}", &[("a", &[1, 1])]),
            (Json, "{\"a\\n\":1,\"a\\n\":2}", &[("a\\n", &[1, 1])]),
            (
                Json,
                "{\"r\":[/*\n*/{\"n\":{},//\n\"n\":[],},],}",
                &[("r.n", &[2, 3])],
            ),
            (Yaml, "", &[]),
            (Yaml, "\n# a\n", &[]),
            (Yaml, "\u{feff}a: 1\na: 2\na: 3\n", &[("a", &[1, 2, 3])]),
            (Yaml, "a : 1\n&x a: 2\n", &[("a", &[1, 2])]),
            (Yaml, "'it''s': 1\n\"it's\": 2\n", &[("it's", &[1, 2])]),
            (Yaml, "1: a\n\"1\": b\n", &[]),
            (Yaml, "True: a\n\"True\": b\n", &[]),
            (Yaml, "\"a: b\": |\n  x: 1\n  x: 1\n", &[]),
            (Yaml, "a: !t &b >-\n  x: 1\n  x: 1\n", &[]),
            (Yaml, "- - a: 1\n    a: 2\n  - a: 3\n", &[("a", &[1, 2])]),
            (Yaml, "s:\n- a: 1\n- a: 1\ns: 1\n", &[("s", &[1, 4])]),
            (Yaml, "a: {\n b: 1,\n b: 1 }\nc: 1\n", &[]),
            (Yaml, "a: http://x:y #b: c\nb:c\nb:c\n", &[]),
        ];
        for (format, text, want) in cases {
            let want = want
                .iter()
                .map(|(path, lines)| ((*path).to_owned(), lines.to_vec()))
                .collect();
            assert_eq!(found(*format, text), Some(want), "{format:?} {text:?}");
        }
    }

    #[test]
    fn a_file_with_too_many_repeats_is_not_read() {
        let json = |n: usize| {
            let keys: Vec<String> = (0..n).map(|i| format!("\"k{i}\":1,\"k{i}\":2")).collect();
            format!("{{{}}}", keys.join(","))
        };
        let yaml = |n: usize| -> String { (0..n).map(|i| format!("k{i}: 1\nk{i}: 2\n")).collect() };
        for (format, at_cap, over) in [
            (Format::Json, json(MAX_REPEATS), json(MAX_REPEATS + 1)),
            (Format::Yaml, yaml(MAX_REPEATS), yaml(MAX_REPEATS + 1)),
        ] {
            let repeats = scan(format, &at_cap).map(|r| r.len());
            assert_eq!(repeats, Some(MAX_REPEATS), "{format:?}");
            assert_eq!(scan(format, &over), None, "{format:?}");
        }
    }

    #[test]
    fn unreadable_text() {
        let json = [
            "{",
            "{\"a",
            "{\"a\\",
            "[[",
            "{} {}",
            "{a: 1}",
            "{\"a\" 1}",
            "/",
            "/* a",
            "nul",
            "{\"\\x\": 1}",
        ];
        for text in json {
            assert_eq!(found(Format::Json, text), None, "{text:?}");
        }
        let yaml = [
            "a:\n\tb: 1\n",
            "-\ta: 1\n",
            "? a\n",
            "a: 1\n...\n",
            "%YAML 1.2\n",
            "--- a\n",
            "{{ if x }}\n",
            "- {% if x %}\n",
            "<% x %>\n",
            "a: \"b\n",
            "'a\n",
            "a: [\n",
            "a: 'b' c\n",
            "a: ['b\n",
            "<<<<<<< ours\na: 1\n",
            "a: 1\n>>>>>>> theirs\n",
        ];
        for text in yaml {
            assert_eq!(found(Format::Yaml, text), None, "{text:?}");
        }
        let deep = |n: usize| "[".repeat(n) + &"]".repeat(n);
        assert_eq!(found(Format::Json, &deep(100)), Some(Vec::new()));
        assert_eq!(found(Format::Json, &deep(10_000)), None);
    }
}
